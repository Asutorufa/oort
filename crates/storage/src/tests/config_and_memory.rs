use super::*;
use crate::stickers;

fn provider(id: &str, name: &str) -> ProviderRecord {
    ProviderRecord {
        id: id.into(),
        name: name.into(),
        kind: ProviderKind::Gemini,
        vendor: oort_agent::Vendor::Gemini,
        catalog_id: None,
        base_url: None,
        api_key: Some("env:GEMINI_API_KEY".into()),
        default_model: "gemini-2.5-flash".into(),
        extra_headers: [("x-org".to_string(), "acme".to_string())].into(),
        default_server_tools: Default::default(),
        extra_body: None,
        is_enabled: true,
        auto_retry: Default::default(),
        defaults: oort_agent::ProviderDefaults {
            reasoning_effort: oort_agent::ReasoningEffort::Low,
            temperature: Some(0.5),
            max_output_tokens: Some(8192),
            context_window: Some(1_000_000),
            timeout_secs: 300,
            top_p: Some(0.9),
            prompt_cache_ttl: Some(oort_agent::PromptCacheTtl::OneHour),
            service_tier: Some(oort_agent::ServiceTierChoice::Flex),
        },
        created_at: 1,
        updated_at: 1,
    }
}

#[tokio::test]
async fn config_crud_and_reference_checks() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    // Seeded offline provider.
    let seeded = s.get_provider("mock").await.unwrap();
    assert_eq!(seeded.kind, ProviderKind::Mock);

    s.create_provider(&provider("p1", "Gemini")).await.unwrap();
    assert!(matches!(
        s.create_provider(&provider("p2", "Gemini")).await,
        Err(StoreError::Conflict(_))
    ));
    let mut p = s.get_provider("p1").await.unwrap();
    assert_eq!(p, provider("p1", "Gemini"));
    p.default_model = "gemini-2.5-pro".into();
    p.updated_at = 2;
    p.defaults.reasoning_effort = oort_agent::ReasoningEffort::Max;
    s.update_provider(&p).await.unwrap();
    assert_eq!(s.get_provider("p1").await.unwrap(), p);
    assert_eq!(s.list_providers().await.unwrap().len(), 2);

    let mcp = McpServerRecord {
        id: "m1".into(),
        name: "fs".into(),
        transport: McpTransportKind::Stdio,
        url: None,
        command: Some("mcp-fs".into()),
        args: vec!["--root".into(), ".".into()],
        env: [("TOKEN".to_string(), "env:FS_TOKEN".to_string())].into(),
        headers: Default::default(),
        auth: McpAuth::None,
        is_enabled: true,
        created_at: 1,
        updated_at: 1,
    };
    s.create_mcp_server(&mcp).await.unwrap();
    assert_eq!(s.get_mcp_server("m1").await.unwrap(), mcp);

    let preset = PresetRecord {
        workspace_roots: Vec::new(),
        id: "r1".into(),
        name: "coder".into(),
        description: "d".into(),
        provider_id: "p1".into(),
        model: String::new(),
        system_prompt: "be terse".into(),
        mcp_server_ids: vec!["m1".into()],
        builtin_tools: false,
        approval_policy: ApprovalPolicyKind::AlwaysAsk,
        skill_ids: vec!["file:review".into()],
        builtin_groups: vec!["memory".into()],
        workspace_root: None,
        reasoning_effort: oort_agent::ReasoningEffort::XHigh,
        visuals: oort_agent::Visuals::Minimal,
        enabled_server_tools: None,
        sticker_packs: Some(vec!["oort-basic".into()]),
        session_mode: oort_agent::SessionMode::Plan,
        bot: oort_agent::BotProfile {
            is_bot: true,
            display_name: Some("Mia · Life Steward".into()),
            avatar_kind: Some("emoji".into()),
            avatar_ref: Some("🌿".into()),
            avatar_pack_version: Some("r1".into()),
            bio: "Keeps your days calm".into(),
            memory_scope: oort_agent::MemoryScope::BotOnly,
            allowed_mcp_servers: Some(vec!["m1".into()]),
            allowed_tools: Some(vec!["memory".into()]),
            sort_order: 2,
            accent: Some("terracotta".into()),
            chat_scene: Some("plugin:oort-rainy-day/rain".into()),
            scene_html: Some("<p>rain</p>".into()),
            pending_review: Some(serde_json::json!({ "bio": "proposed" })),
        },
        created_at: 1,
        updated_at: 1,
    };
    let seeded_bot = s.get_preset("oort").await.unwrap();
    assert!(seeded_bot.bot.is_bot);
    assert_eq!(seeded_bot.bot.display_name.as_deref(), Some("Oort"));
    assert_eq!(seeded_bot.bot.avatar_kind.as_deref(), Some("image"));
    assert_eq!(
        seeded_bot.bot.avatar_ref.as_deref(),
        Some("/api/bots/oort/avatar/anchor?v=builtin1")
    );
    assert_eq!(
        seeded_bot.bot.avatar_pack_version.as_deref(),
        Some("builtin1")
    );

    s.create_preset(&preset).await.unwrap();
    let presets = s.list_presets().await.unwrap();
    assert!(presets.contains(&preset));
    assert!(presets.iter().any(|p| p.id == "oort"));
    // A legacy preset's single root is its only (primary) folder.
    let mut legacy = preset.clone();
    legacy.workspace_root = Some("/srv/notes".into());
    let roots = legacy.effective_workspace_roots();
    assert_eq!(roots.len(), 1);
    assert!(roots[0].is_primary && roots[0].path == "/srv/notes");
    // Several folders round-trip.
    let mut multi = preset.clone();
    multi.workspace_root = Some("/srv/b".into());
    multi.workspace_roots = vec![
        oort_agent::WorkspaceRootSpec {
            path: "/srv/a".into(),
            alias: Some("a".into()),
            is_primary: false,
            read_only: true,
        },
        oort_agent::WorkspaceRootSpec {
            path: "/srv/b".into(),
            alias: None,
            is_primary: true,
            read_only: false,
        },
    ];
    multi.updated_at = 2;
    s.update_preset(&multi).await.unwrap();
    assert_eq!(s.get_preset("r1").await.unwrap(), multi);
    assert_eq!(multi.effective_workspace_roots(), multi.workspace_roots);
    s.update_preset(&preset).await.unwrap();
    assert_eq!(s.get_preset("r1").await.unwrap().workspace_roots, vec![]);

    // Referenced records cannot be deleted; the error names the preset.
    for r in [
        s.delete_provider("p1").await,
        s.delete_mcp_server("m1").await,
    ] {
        match r {
            Err(StoreError::Conflict(m)) => assert!(m.contains("coder"), "{m}"),
            other => panic!("{other:?}"),
        }
    }
    // A preset pointing at an unknown provider is rejected by the foreign key.
    let mut bad = preset.clone();
    bad.id = "r2".into();
    bad.name = "bad".into();
    bad.provider_id = "missing".into();
    assert!(matches!(
        s.create_preset(&bad).await,
        Err(StoreError::Conflict(_))
    ));

    s.delete_preset("r1").await.unwrap();
    s.delete_mcp_server("m1").await.unwrap();
    s.delete_provider("p1").await.unwrap();
    assert!(matches!(
        s.get_provider("p1").await,
        Err(StoreError::NotFound(_))
    ));
    assert!(matches!(
        s.update_preset(&preset).await,
        Err(StoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn oauth_tokens_upsert_keep_long_scopes_and_cascade() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    let server = McpServerRecord {
        id: "m1".into(),
        name: "remote".into(),
        transport: McpTransportKind::StreamableHttp,
        url: Some("http://x/mcp".into()),
        command: None,
        args: vec![],
        env: Default::default(),
        headers: Default::default(),
        auth: McpAuth::OAuth {
            config: Default::default(),
        },
        is_enabled: true,
        created_at: 1,
        updated_at: 1,
    };
    s.create_mcp_server(&server).await.unwrap();
    assert!(s.get_oauth_token("m1").await.unwrap().is_none());

    let long_scope = (0..700)
        .map(|i| format!("scope:{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    assert!(long_scope.len() > 4096);
    let mut t = OAuthTokenRecord {
        server_id: "m1".into(),
        issuer: "http://as".into(),
        resource: "http://x/mcp".into(),
        token_endpoint: "http://as/token".into(),
        registration_endpoint: Some("http://as/register".into()),
        client_id: "c1".into(),
        client_secret: None,
        client_source: OAuthClientSource::Dcr,
        redirect_uri: "https://oort/api/mcp/oauth/callback".into(),
        access_token: Some("at".into()),
        refresh_token: Some("rt".into()),
        expires_at: Some(123),
        scopes: long_scope.clone(),
        status: OAuthStatus::Connected,
        updated_at: 1,
    };
    s.put_oauth_token(&t).await.unwrap();
    assert_eq!(s.get_oauth_token("m1").await.unwrap().unwrap(), t);
    t.access_token = Some("at2".into());
    t.status = OAuthStatus::AuthRequired;
    s.put_oauth_token(&t).await.unwrap();
    let got = s.get_oauth_token("m1").await.unwrap().unwrap();
    assert_eq!(got, t);
    assert_eq!(got.scopes, long_scope, "never truncated");
    // Refreshing tokens never touches the server record (it versions pooled connections).
    assert_eq!(s.get_mcp_server("m1").await.unwrap().updated_at, 1);

    s.delete_mcp_server("m1").await.unwrap();
    assert!(s.get_oauth_token("m1").await.unwrap().is_none(), "cascades");
}

#[tokio::test]
async fn skill_versions_are_kept_and_guard_updates() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    let v1 = SkillRecord {
        id: "k1".into(),
        name: "release".into(),
        description: "Release it".into(),
        body: "1. tag".into(),
        allowed_tools: vec!["read_file".into()],
        tags: vec![],
        invocation: Default::default(),
        version: 1,
        author: Default::default(),
        session_id: None,
        created_at: 1,
        updated_at: 1,
    };
    s.create_skill(&v1).await.unwrap();
    assert!(s.list_skill_versions("k1").await.unwrap().is_empty());

    let v2 = SkillRecord {
        body: "1. test\n2. tag".into(),
        author: oort_agent::SkillAuthor::Agent,
        session_id: Some("chat".into()),
        updated_at: 2,
        version: 2,
        ..v1.clone()
    };
    s.update_skill_at(&v2, 1).await.unwrap();
    assert_eq!(s.get_skill("k1").await.unwrap(), v2);
    assert_eq!(
        s.list_skill_versions("k1").await.unwrap(),
        std::slice::from_ref(&v1)
    );

    // Made for version 1, which is gone: nothing is written.
    let stale = SkillRecord {
        body: "stale".into(),
        ..v1.clone()
    };
    assert!(matches!(
        s.update_skill_at(&stale, 1).await,
        Err(StoreError::Conflict(_))
    ));
    assert!(matches!(
        s.update_skill_at(
            &SkillRecord {
                id: "gone".into(),
                ..stale
            },
            1
        )
        .await,
        Err(StoreError::NotFound(_))
    ));
    // The same content again is not a new version; clearing a field is.
    s.update_skill(&v2).await.unwrap();
    assert_eq!(s.list_skill_versions("k1").await.unwrap().len(), 1);
    s.update_skill(&SkillRecord {
        allowed_tools: vec![],
        ..v2.clone()
    })
    .await
    .unwrap();
    assert_eq!(s.get_skill("k1").await.unwrap().version, 3);
    assert_eq!(s.list_skill_versions("k1").await.unwrap(), [v2, v1]);

    s.delete_skill("k1").await.unwrap();
    assert!(s.list_skill_versions("k1").await.unwrap().is_empty());

    assert!(s.get_skill_settings().await.unwrap().suggest_updates);
    let off = oort_agent::SkillSettings {
        suggest_updates: false,
    };
    s.save_skill_settings(&off).await.unwrap();
    assert_eq!(s.get_skill_settings().await.unwrap(), off);
}

#[tokio::test]
async fn skills_crud() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    let mut k = SkillRecord {
        id: "k1".into(),
        name: "code-review".into(),
        description: "Review a diff".into(),
        body: "# Steps\n1. read".into(),
        allowed_tools: vec!["read_file".into()],
        tags: vec!["dev".into()],
        invocation: Default::default(),
        version: 1,
        author: Default::default(),
        session_id: None,
        created_at: 1,
        updated_at: 1,
    };
    s.create_skill(&k).await.unwrap();
    let mut dup = k.clone();
    dup.id = "k2".into();
    assert!(matches!(
        s.create_skill(&dup).await,
        Err(StoreError::Conflict(_))
    ));
    k.body = "changed".into();
    s.update_skill(&k).await.unwrap();
    k.version = 2;
    assert_eq!(s.get_skill("k1").await.unwrap(), k);
    assert_eq!(s.list_skills().await.unwrap().len(), 1);
    s.delete_skill("k1").await.unwrap();
    assert!(matches!(
        s.get_skill("k1").await,
        Err(StoreError::NotFound(_))
    ));
}

// ----- agent foundation ----------------------------------------------------------------------

fn memory(id: &str, title: &str, content: &str, tags: &[&str], scope: &str) -> MemoryRecord {
    MemoryRecord {
        tags: tags.iter().map(|t| t.to_string()).collect(),
        scope: scope.into(),
        ..MemoryRecord::new(id, title, content, 1)
    }
}

#[tokio::test]
async fn memories_full_text_search_in_japanese_chinese_and_english() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    for m in [
        memory(
            "m1",
            "コーディング規約",
            "このプロジェクトではタブではなくスペース4つでインデントする",
            &["style"],
            "global",
        ),
        memory(
            "m2",
            "部署配置",
            "生产环境部署使用蓝绿发布策略，回滚时间不超过五分钟",
            &["ops"],
            "global",
        ),
        memory(
            "m3",
            "Deploy checklist",
            "Always run the database migrations before restarting the API servers",
            &["ops"],
            "proj-a",
        ),
        memory(
            "m4",
            "好み",
            "ユーザーは返答を簡潔な箇条書きで受け取るのを好む",
            &["prefs"],
            "global",
        ),
    ] {
        s.create_memory(&m).await.unwrap();
    }
    let ids = |hits: Vec<MemoryHit>| hits.into_iter().map(|h| h.memory.id).collect::<Vec<_>>();
    let q = |text: &str| MemoryQuery {
        text: text.into(),
        ..Default::default()
    };

    assert_eq!(
        ids(s.search_memories(&q("インデント")).await.unwrap()),
        ["m1"]
    );
    assert_eq!(
        ids(s.search_memories(&q("蓝绿发布")).await.unwrap()),
        ["m2"]
    );
    assert_eq!(
        ids(s.search_memories(&q("database migrations")).await.unwrap()),
        ["m3"]
    );
    assert_eq!(
        ids(s.search_memories(&q("箇条書き")).await.unwrap()),
        ["m4"]
    );
    // Short (< 3 chars) queries fall back to LIKE.
    assert_eq!(ids(s.search_memories(&q("規約")).await.unwrap()), ["m1"]);
    assert_eq!(ids(s.search_memories(&q("回滚")).await.unwrap()), ["m2"]);
    // Tag and scope filters; FTS scores are positive.
    let ops = s
        .search_memories(&MemoryQuery {
            text: String::new(),
            tags: vec!["ops".into()],
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(ops.len(), 2);
    let scoped = s
        .search_memories(&MemoryQuery {
            text: "migrations".into(),
            scope: Some("proj-a".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(scoped.len(), 1);
    assert!(scoped[0].score > 0.0);
    assert!(
        s.search_memories(&MemoryQuery {
            text: "migrations".into(),
            scope: Some("global".into()),
            ..Default::default()
        })
        .await
        .unwrap()
        .is_empty()
    );
    // Punctuation in queries is literal, not FTS syntax.
    assert!(s.search_memories(&q("\"AND OR*")).await.is_ok());

    // Updates are re-indexed; deletes leave the index.
    let mut m = s.get_memory("m3").await.unwrap();
    m.content = "Rotate the TLS certificates every quarter".into();
    s.update_memory(&m).await.unwrap();
    assert!(
        s.search_memories(&q("migrations"))
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        ids(s.search_memories(&q("certificates")).await.unwrap()),
        ["m3"]
    );
    s.delete_memory("m3").await.unwrap();
    assert!(
        s.search_memories(&q("certificates"))
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn memory_notebook_fields_round_trip_and_filter() {
    use oort_agent::{MemoryAuthor, MemoryCategory, MemoryReader, MemoryVisibility};
    let s = SqliteSessionStore::in_memory().await.unwrap();
    let mut seat = MemoryRecord {
        category: MemoryCategory::Preferences,
        scope_type: MemoryVisibility::SelectedBots,
        allowed_bot_ids: vec!["mia".into()],
        source_session_id: Some("s1".into()),
        source_message_id: Some("call-1".into()),
        updated_by: MemoryAuthor::User,
        ..MemoryRecord::new("seat", "Seat", "Prefers window seats", 1)
    };
    s.create_memory(&seat).await.unwrap();
    s.create_memory(&MemoryRecord::new("shared", "Shared", "Lives in Osaka", 1))
        .await
        .unwrap();
    assert_eq!(s.get_memory("seat").await.unwrap(), seat);

    let ids = |hits: Vec<MemoryHit>| hits.into_iter().map(|h| h.memory.id).collect::<Vec<_>>();
    let query = |reader: Option<MemoryReader>| MemoryQuery {
        reader,
        enabled: Some(true),
        ..Default::default()
    };
    let mia = MemoryReader {
        bot_id: Some("mia".into()),
        shared: false,
    };
    assert_eq!(
        ids(s.search_memories(&query(Some(mia.clone()))).await.unwrap()),
        ["seat"]
    );
    assert_eq!(
        ids(s
            .search_memories(&query(Some(MemoryReader::shared())))
            .await
            .unwrap()),
        ["shared"]
    );
    let prefs = MemoryQuery {
        category: Some(MemoryCategory::Preferences),
        ..Default::default()
    };
    assert_eq!(ids(s.search_memories(&prefs).await.unwrap()), ["seat"]);

    seat.enabled = false;
    s.update_memory(&seat).await.unwrap();
    assert!(
        s.search_memories(&query(Some(mia)))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(!s.get_memory("seat").await.unwrap().enabled);
}

#[tokio::test]
async fn subagent_sessions_form_a_tree_hidden_from_the_list() {
    let h = Harness::new(vec![]).await;
    let (parent, _) = h.create(vec![Message::user("p")]).await;
    let frozen = FrozenToolset::freeze(executor(&[]).as_ref()).unwrap();
    let child_state = AgentState::with_tools("child", vec![Message::user("c")], &frozen);
    let mk = |pid: &str, depth: u32| NewSession {
        provider: "mock".into(),
        model: "m".into(),
        lineage: Lineage {
            parent_session_id: Some(pid.into()),
            parent_tool_call_id: Some("call_1".into()),
            depth,
            workspace_root: Some("/tmp/ws".into()),
            builtin_groups: vec!["utilities".into()],
            forked_from: None,
            branch_root_id: None,
            fork_point_seq: None,
            ..Default::default()
        },
        ..Default::default()
    };
    let child = h
        .store
        .create_session(mk(&parent, 1), &child_state)
        .await
        .unwrap();
    let grandchild = h
        .store
        .create_session(mk(&child, 2), &child_state)
        .await
        .unwrap();

    let top: Vec<String> = h
        .store
        .list_sessions()
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(
        top,
        std::slice::from_ref(&parent),
        "children are not top-level sessions"
    );
    let kids = h.store.list_children(&parent).await.unwrap();
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0].lineage.depth, 1);
    assert_eq!(kids[0].lineage.builtin_groups, ["utilities"]);
    assert_eq!(kids[0].lineage.workspace_root.as_deref(), Some("/tmp/ws"));

    let err = sqlx::query("UPDATE sessions SET workspace_root = '/' WHERE id = ?")
        .bind(&child)
        .execute(h.store.pool())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("immutable"), "{err}");

    // Deleting the parent removes the whole tree.
    h.store.delete_session(&parent).await.unwrap();
    for id in [&parent, &child, &grandchild] {
        assert!(matches!(
            h.store.load_state(id).await,
            Err(StoreError::NotFound(_))
        ));
    }
}

#[tokio::test]
async fn loaded_skills_and_skill_invocation_round_trip() {
    let h = Harness::new(vec![]).await;
    let (id, mut state) = h.create(vec![Message::user("x")]).await;
    state.loaded_skills.insert("review".into());
    h.store
        .update_session_status(&id, &SessionSnapshot::from_state(&state))
        .await
        .unwrap();
    let loaded = h.store.load_state(&id).await.unwrap().state;
    assert!(loaded.loaded_skills.contains("review"));

    let k = SkillRecord {
        id: "k".into(),
        name: "deep-dive".into(),
        description: "d".into(),
        body: "b".into(),
        allowed_tools: vec![],
        tags: vec![],
        invocation: SkillInvocation {
            user_invocable: false,
            argument_hint: Some("<topic>".into()),
            execution_mode: SkillExecutionMode::Subagent,
            subagent_profile: Some("researcher".into()),
        },
        version: 1,
        author: Default::default(),
        session_id: None,
        created_at: 1,
        updated_at: 1,
    };
    h.store.create_skill(&k).await.unwrap();
    assert_eq!(h.store.get_skill("k").await.unwrap(), k);
}

#[tokio::test]
async fn worktree_binding_loads_and_detaches_on_cleanup() {
    use crate::worktrees::{NewSessionWorktree, WorktreeStore};
    let h = Harness::new(vec![]).await;
    let wt = h
        .store
        .create_worktree(NewSessionWorktree {
            id: "wt1".into(),
            session_id: "s-wt".into(),
            source_repo_path: "/repo".into(),
            worktree_path: "/wt/1".into(),
            branch_name: "oort/x-1".into(),
            base_ref: "main".into(),
            base_commit_sha: "abc123".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let frozen = FrozenToolset::freeze(executor(&[]).as_ref()).unwrap();
    let state = AgentState::with_tools("s", vec![Message::user("hi")], &frozen);
    let id = h
        .store
        .create_session(
            NewSession {
                id: Some("s-wt".into()),
                provider: "mock".into(),
                model: "m".into(),
                lineage: Lineage {
                    workspace_root: Some("/repo".into()),
                    worktree: Some(wt.binding()),
                    ..Default::default()
                },
                ..Default::default()
            },
            &state,
        )
        .await
        .unwrap();
    let meta = h.store.load_state(&id).await.unwrap().meta;
    assert_eq!(meta.lineage.worktree, Some(wt.binding()));
    let listed = h.store.list_sessions().await.unwrap();
    assert_eq!(
        listed[0].lineage.worktree.as_ref().unwrap().branch,
        "oort/x-1"
    );
    assert_eq!(
        h.store.worktree_sessions("wt1").await.unwrap(),
        std::slice::from_ref(&id)
    );

    h.store.set_worktree_status("wt1", "removed").await.unwrap();
    let meta = h.store.load_state(&id).await.unwrap().meta;
    assert_eq!(meta.lineage.worktree, None);
    assert_eq!(meta.lineage.workspace_root.as_deref(), Some("/repo"));
    assert!(h.store.worktree_sessions("wt1").await.unwrap().is_empty());
}

fn new_sticker(id: &str, label: &str, emoji: &str, mood: &[&str]) -> stickers::NewSticker {
    stickers::NewSticker {
        id: id.into(),
        file: format!("{id}.png"),
        format: "png".into(),
        label: label.into(),
        emoji: emoji.into(),
        text: String::new(),
        mood: mood.iter().map(|m| m.to_string()).collect(),
        when: String::new(),
        tagged: true,
        bytes: Some(b"\x89PNG\r\n\x1a\n".to_vec()),
    }
}

#[tokio::test]
async fn sticker_packs_store_search_and_replace() {
    use stickers::{NewStickerPack, StickerEdit, StickerStore};
    let s = SqliteSessionStore::in_memory().await.unwrap();
    // The built-in pack has rows only; syncing again keeps what people changed.
    let builtin = NewStickerPack {
        id: "oort-basic".into(),
        name: "Oort Basic".into(),
        version: "1".into(),
        builtin: true,
        telegram_set: None,
        stickers: vec![stickers::NewSticker {
            bytes: None,
            ..new_sticker("wave", "Hi", "👋", &["greeting"])
        }],
    };
    s.sync_builtin_sticker_pack(&builtin).await.unwrap();
    s.update_sticker(
        "oort-basic",
        "wave",
        StickerEdit {
            label: Some("Hello".into()),
            starred: Some(true),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    s.sync_builtin_sticker_pack(&builtin).await.unwrap();
    let wave = s.get_sticker("oort-basic", "wave").await.unwrap().unwrap();
    assert_eq!((wave.label.as_str(), wave.starred), ("Hello", true));
    assert!(s.delete_sticker_pack("oort-basic").await.is_err());

    let pack = NewStickerPack {
        id: "cats".into(),
        name: "Cat Memes".into(),
        version: "1".into(),
        builtin: false,
        telegram_set: None,
        stickers: vec![
            new_sticker("side_eye", "呆れ", "😒", &["呆れ", "ツッコミ"]),
            new_sticker("party", "Celebrate", "🎉", &["celebration", "success"]),
        ],
    };
    let stored = s.put_sticker_pack(pack.clone(), false).await.unwrap();
    assert_eq!(
        (stored.sticker_count, stored.tagged_count, stored.ai_enabled),
        (2, 2, false)
    );
    assert!(matches!(
        s.put_sticker_pack(pack.clone(), false).await,
        Err(StoreError::Conflict(_))
    ));
    let file = s.get_sticker("cats", "party").await.unwrap().unwrap();
    assert_eq!(
        s.read_sticker_file(&file).await.unwrap(),
        b"\x89PNG\r\n\x1a\n"
    );

    // Short (emoji, two-character Japanese) and long terms; pack filters.
    let ids = |v: Vec<stickers::Sticker>| v.into_iter().map(|s| s.id).collect::<Vec<_>>();
    assert_eq!(
        ids(s.search_stickers("呆れ", None, 8).await.unwrap()),
        ["side_eye"]
    );
    assert_eq!(
        ids(s.search_stickers("🎉", None, 8).await.unwrap()),
        ["party"]
    );
    assert_eq!(
        ids(s.search_stickers("celebration", None, 8).await.unwrap()),
        ["party"]
    );
    assert_eq!(
        ids(s.search_stickers("cat memes", None, 8).await.unwrap()).len(),
        2
    );
    assert!(
        s.search_stickers("celebration", Some(&["oort-basic".into()]), 8)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        s.search_stickers("celebration", Some(&[]), 8)
            .await
            .unwrap()
            .is_empty()
    );

    // Usage feeds "recent"; edits are searchable at once.
    s.record_sticker_use("cats", "party").await.unwrap();
    assert!(
        s.get_sticker("cats", "party")
            .await
            .unwrap()
            .unwrap()
            .last_used_at
            .is_some()
    );
    s.update_sticker(
        "cats",
        "side_eye",
        StickerEdit {
            mood: Some(vec!["unimpressed".into()]),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        ids(s.search_stickers("unimpressed", None, 8).await.unwrap()),
        ["side_eye"]
    );

    // Replacing keeps stars of stickers that stay and drops the rest (and their files).
    s.update_sticker(
        "cats",
        "party",
        StickerEdit {
            starred: Some(true),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let mut next = pack.clone();
    next.stickers.remove(0);
    next.stickers[0].label = "Yay".into();
    s.put_sticker_pack(next, true).await.unwrap();
    let left = s.list_stickers(Some("cats")).await.unwrap();
    assert_eq!(left.len(), 1);
    assert!(left[0].starred && left[0].label == "Yay");
    assert!(!s.stickers_dir().join("cats/side_eye.png").exists());

    let off = s
        .set_sticker_pack_switches("cats", Some(false), Some(true))
        .await
        .unwrap();
    assert!(!off.enabled && off.ai_enabled);
    s.delete_sticker_pack("cats").await.unwrap();
    assert!(s.list_stickers(Some("cats")).await.unwrap().is_empty());
    assert!(!s.stickers_dir().join("cats").exists());
    assert_eq!(s.list_sticker_packs().await.unwrap().len(), 1);
}

#[tokio::test]
async fn browser_connector_migration_updates_args_incrementally() {
    let s = SqliteSessionStore::in_memory().await.unwrap();
    let mk = |id: &str, name: &str, command: &str, args: &[&str]| McpServerRecord {
        id: id.into(),
        name: name.into(),
        transport: McpTransportKind::Stdio,
        url: None,
        command: Some(command.into()),
        args: args.iter().map(|a| (*a).into()).collect(),
        env: Default::default(),
        headers: Default::default(),
        auth: McpAuth::None,
        is_enabled: true,
        created_at: 1,
        updated_at: 1,
    };

    s.create_mcp_server(&mk(
        "b1",
        "browser",
        "npx",
        &["-y", "chrome-devtools-mcp@latest", "--slim", "--headless"],
    ))
    .await
    .unwrap();
    s.create_mcp_server(&mk(
        "b2",
        "browser-custom",
        "npx",
        &[
            "-y",
            "chrome-devtools-mcp@latest",
            "--slim",
            "--headless",
            "--viewport=1440x900",
            "--chromeArg=--proxy-server=http://127.0.0.1:8080",
        ],
    ))
    .await
    .unwrap();
    s.create_mcp_server(&mk(
        "b3",
        "browser-auto",
        "npx",
        &[
            "-y",
            "chrome-devtools-mcp@latest",
            "--slim",
            "--autoConnect",
        ],
    ))
    .await
    .unwrap();
    s.create_mcp_server(&mk(
        "other",
        "docs",
        "npx",
        &["-y", "@modelcontextprotocol/server-filesystem", "/tmp"],
    ))
    .await
    .unwrap();

    sqlx::raw_sql(include_str!(
        "../../migrations/0059_browser_connector_defaults.sql"
    ))
    .execute(s.pool())
    .await
    .unwrap();

    assert_eq!(
        s.get_mcp_server("b1").await.unwrap().args,
        vec![
            "-y",
            "chrome-devtools-mcp@latest",
            "--headless",
            "--viewport=1280x720",
            "--chromeArg=--use-gl=angle",
            "--chromeArg=--use-angle=swiftshader",
            "--chromeArg=--enable-unsafe-swiftshader",
            "--chromeArg=--enable-webgl",
            "--chromeArg=--ignore-gpu-blocklist",
        ]
    );
    assert_eq!(
        s.get_mcp_server("b2").await.unwrap().args,
        vec![
            "-y",
            "chrome-devtools-mcp@latest",
            "--headless",
            "--viewport=1440x900",
            "--chromeArg=--proxy-server=http://127.0.0.1:8080",
            "--chromeArg=--use-gl=angle",
            "--chromeArg=--use-angle=swiftshader",
            "--chromeArg=--enable-unsafe-swiftshader",
            "--chromeArg=--enable-webgl",
            "--chromeArg=--ignore-gpu-blocklist",
        ]
    );
    assert_eq!(
        s.get_mcp_server("b3").await.unwrap().args,
        vec!["-y", "chrome-devtools-mcp@latest", "--autoConnect"]
    );
    assert_eq!(
        s.get_mcp_server("other").await.unwrap().args,
        vec!["-y", "@modelcontextprotocol/server-filesystem", "/tmp"]
    );
}
