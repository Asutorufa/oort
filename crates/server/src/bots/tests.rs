use std::sync::Arc;

use oort_agent::{BotProfile, MemoryQuery, MemoryRecord, MemoryScope, MemoryStore, PresetRecord};
use oort_storage::SqliteSessionStore;
use oort_tools::Group;

use super::{Cap, MemoryPolicy, persona_prompt, private_scope};

fn preset(bot: BotProfile) -> PresetRecord {
    PresetRecord {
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

fn memory(id: &str, scope: &str) -> MemoryRecord {
    MemoryRecord {
        id: id.into(),
        title: format!("note {id}"),
        content: "kyoto hotel".into(),
        tags: vec![],
        scope: scope.into(),
        created_at: 1,
        updated_at: 1,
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
    store
        .create_memory(&memory("shared", "global"))
        .await
        .unwrap();
    store
        .create_memory(&memory("mine", &private_scope("mia")))
        .await
        .unwrap();
    store
        .create_memory(&memory("theirs", &private_scope("leo")))
        .await
        .unwrap();
    let ids = |hits: Vec<oort_agent::MemoryHit>| {
        let mut v: Vec<String> = hits.into_iter().map(|h| h.memory.id).collect();
        v.sort();
        v
    };
    let q = MemoryQuery::default();

    // A plain session sees no private notebook and cannot write into one.
    let plain = MemoryPolicy::wrap(None, store.clone());
    assert_eq!(ids(plain.search_memories(&q).await.unwrap()), ["shared"]);
    assert!(plain.get_memory("mine").await.is_err());
    assert!(
        plain
            .create_memory(&memory("x", &private_scope("mia")))
            .await
            .is_err()
    );

    let policy = |scope| MemoryPolicy {
        bot_id: "mia".into(),
        scope,
    };
    // bot_only: just its own notebook, and every write lands there.
    let only = MemoryPolicy::wrap(Some(&policy(MemoryScope::BotOnly)), store.clone());
    assert_eq!(ids(only.search_memories(&q).await.unwrap()), ["mine"]);
    only.create_memory(&memory("new", "global")).await.unwrap();
    assert_eq!(
        store.get_memory("new").await.unwrap().scope,
        private_scope("mia")
    );
    assert!(only.delete_memory("shared").await.is_err());

    // custom: shared + own, never another bot's.
    let custom = MemoryPolicy::wrap(Some(&policy(MemoryScope::Custom)), store.clone());
    assert_eq!(
        ids(custom.search_memories(&q).await.unwrap()),
        ["mine", "new", "shared"]
    );
    assert!(custom.get_memory("theirs").await.is_err());
}
