use std::sync::Arc;

use oort_agent::{
    BotProfile, MemoryQuery, MemoryRecord, MemoryScope, MemoryStore, MemoryVisibility, PresetRecord,
};
use oort_storage::SqliteSessionStore;
use oort_tools::Group;

use super::{Cap, MemoryPolicy, persona_prompt};

fn preset(bot: BotProfile) -> PresetRecord {
    PresetRecord {
        workspace_roots: Vec::new(),
        id: "mia".into(),
        name: "mia".into(),
        description: String::new(),
        provider_id: "p".into(),
        model: String::new(),
        system_prompt: String::new(),
        mcp_server_ids: vec![],
        builtin_tools: true,
        approval_policy: Default::default(),
        skill_ids: vec![],
        builtin_groups: vec![],
        workspace_root: None,
        reasoning_effort: Default::default(),
        visuals: Default::default(),
        enabled_server_tools: None,
        sticker_packs: None,
        session_mode: Default::default(),
        bot,
        created_at: 0,
        updated_at: 0,
    }
}

/// A memory readable by `bots` (none: the shared notebook).
fn memory(id: &str, bots: &[&str]) -> MemoryRecord {
    MemoryRecord {
        scope_type: match bots.len() {
            0 => MemoryVisibility::Global,
            1 => MemoryVisibility::BotOnly,
            _ => MemoryVisibility::SelectedBots,
        },
        allowed_bot_ids: bots.iter().map(|b| b.to_string()).collect(),
        ..MemoryRecord::new(id, format!("note {id}"), "kyoto hotel", 1)
    }
}

#[test]
fn caps_servers_and_groups_only_for_bots() {
    let bot = preset(BotProfile {
        is_bot: true,
        allowed_mcp_servers: Some(vec!["gmail".into()]),
        allowed_tools: Some(vec!["memory".into()]),
        ..Default::default()
    });
    let cap = Cap::of(Some(&bot)).unwrap();
    let mut servers = vec!["gmail".to_string(), "github".to_string()];
    cap.clamp_servers(&mut servers);
    assert_eq!(servers, ["gmail"]);
    let mut groups = vec![Group::Memory, Group::Workspace, Group::SessionControl];
    cap.clamp_groups(&mut groups);
    assert_eq!(groups, [Group::Memory]);
    assert!(cap.check_workspace(true).is_err());
    assert!(cap.check_workspace(false).is_ok());

    // The same allowlists on a plain preset cap nothing.
    let plain = preset(BotProfile {
        is_bot: false,
        ..bot.bot.clone()
    });
    let cap = Cap::of(Some(&plain)).unwrap();
    let mut servers = vec!["github".to_string()];
    cap.clamp_servers(&mut servers);
    assert_eq!(servers, ["github"]);
    assert!(cap.check_workspace(true).is_ok());
}

#[test]
fn persona_is_frozen_in_front_of_instructions() {
    let bot = preset(BotProfile {
        is_bot: true,
        display_name: Some("Mia · Life Steward".into()),
        bio: "keeps your days calm".into(),
        ..Default::default()
    });
    assert_eq!(
        persona_prompt(&bot, "Be brief."),
        "You are Mia · Life Steward, keeps your days calm.\n\nBe brief."
    );
    assert_eq!(persona_prompt(&preset(BotProfile::default()), "x"), "x");
}

#[tokio::test]
async fn memory_scopes_keep_private_notebooks_apart() {
    let store: Arc<dyn MemoryStore> = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    for m in [
        memory("shared", &[]),
        memory("mine", &["mia"]),
        memory("theirs", &["leo"]),
        memory("both", &["mia", "leo"]),
        MemoryRecord {
            enabled: false,
            ..memory("paused", &[])
        },
    ] {
        store.create_memory(&m).await.unwrap();
    }
    let ids = |hits: Vec<oort_agent::MemoryHit>| {
        let mut v: Vec<String> = hits.into_iter().map(|h| h.memory.id).collect();
        v.sort();
        v
    };
    let q = MemoryQuery::default();

    // A plain session sees the shared notebook only, never a paused memory, and writes there.
    let plain = MemoryPolicy::wrap(None, store.clone());
    assert_eq!(ids(plain.search_memories(&q).await.unwrap()), ["shared"]);
    assert!(plain.get_memory("mine").await.is_err());
    assert!(plain.get_memory("paused").await.is_err());
    plain.create_memory(&memory("x", &["mia"])).await.unwrap();
    assert_eq!(
        store.get_memory("x").await.unwrap().scope_type,
        MemoryVisibility::Global
    );

    let policy = |scope| MemoryPolicy {
        bot_id: "mia".into(),
        scope,
    };
    // bot_only: just the memories naming it, and every write lands in its own notebook.
    let only = MemoryPolicy::wrap(Some(&policy(MemoryScope::BotOnly)), store.clone());
    assert_eq!(
        ids(only.search_memories(&q).await.unwrap()),
        ["both", "mine"]
    );
    only.create_memory(&memory("new", &[])).await.unwrap();
    let new = store.get_memory("new").await.unwrap();
    assert_eq!(new.scope_type, MemoryVisibility::BotOnly);
    assert_eq!(new.allowed_bot_ids, ["mia"]);
    assert!(only.delete_memory("shared").await.is_err());

    // custom: shared + its own, never another bot's.
    let custom = MemoryPolicy::wrap(Some(&policy(MemoryScope::Custom)), store.clone());
    assert_eq!(
        ids(custom.search_memories(&q).await.unwrap()),
        ["both", "mine", "new", "shared", "x"]
    );
    assert!(custom.get_memory("theirs").await.is_err());

    // global: the shared notebook plus what the person shared with it; writes stay shared.
    let global = MemoryPolicy::wrap(Some(&policy(MemoryScope::Global)), store.clone());
    assert_eq!(
        ids(global.search_memories(&q).await.unwrap()),
        ["both", "mine", "new", "shared", "x"]
    );

    // An agent update keeps who may read it and whether it is on.
    let mut both = custom.get_memory("both").await.unwrap();
    both.scope_type = MemoryVisibility::Global;
    both.allowed_bot_ids.clear();
    custom.update_memory(&both).await.unwrap();
    let both = store.get_memory("both").await.unwrap();
    assert_eq!(both.scope_type, MemoryVisibility::SelectedBots);
    assert_eq!(both.allowed_bot_ids, ["mia", "leo"]);
}

#[test]
fn avatar_refs_are_checked() {
    use super::{MAX_AVATAR_REF, check_avatar};
    let image = |r: &str| check_avatar(Some("image"), Some(r));
    // Accepted: web URLs, the server's own paths and raster data URLs.
    assert!(image("https://example.com/a.png").is_ok());
    assert!(image("HTTP://example.com/a.png").is_ok());
    assert!(image("/api/stickers/x.png").is_ok());
    for kind in ["png", "jpeg", "webp", "gif"] {
        assert!(
            image(&format!("data:image/{kind};base64,AAAA+/==")).is_ok(),
            "{kind}"
        );
    }
    // Refused: SVG and other data, scripts, other schemes, broken payloads and stray quotes.
    for bad in [
        "data:image/svg+xml;base64,PHN2Zz4=",
        "data:text/html;base64,PGI+",
        "data:image/png,raw",
        "data:image/png;base64,",
        "data:image/png;base64,AA AA",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "https://x.test/a.png\" onerror=\"x",
        "//example.com/a.png",
        "a.png",
    ] {
        assert!(image(bad).is_err(), "{bad}");
    }
    // The size cap holds for every kind; other kinds are not otherwise checked.
    let big = format!("data:image/png;base64,{}", "A".repeat(MAX_AVATAR_REF));
    assert!(image(&big).is_err());
    assert!(check_avatar(Some("emoji"), Some(&"x".repeat(MAX_AVATAR_REF + 1))).is_err());
    assert!(check_avatar(Some("emoji"), Some("🌿")).is_ok());
    assert!(check_avatar(Some("image"), None).is_ok());
}
