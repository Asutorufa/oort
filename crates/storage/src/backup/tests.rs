use std::collections::BTreeMap;

use super::plan::Op;
use super::*;
use crate::analytics::AnalyticsStore;
use oort_agent::{ConfigStore, MemoryStore, ProviderKind, SkillStore};

async fn store() -> SqliteSessionStore {
    SqliteSessionStore::in_memory().await.unwrap()
}

fn provider(id: &str, name: &str, key: &str) -> ProviderRecord {
    ProviderRecord {
        id: id.into(),
        name: name.into(),
        kind: ProviderKind::OpenaiCompatible,
        vendor: Default::default(),
        catalog_id: None,
        base_url: None,
        api_key: Some(key.into()),
        default_model: "m".into(),
        extra_headers: BTreeMap::from([("X-Key".into(), "secret".into())]),
        default_server_tools: Default::default(),
        extra_body: None,
        is_enabled: true,
        auto_retry: Default::default(),
        defaults: Default::default(),
        created_at: 1,
        updated_at: 1,
    }
}

fn preset(id: &str, name: &str, provider_id: &str) -> PresetRecord {
    PresetRecord {
        workspace_roots: Vec::new(),
        id: id.into(),
        name: name.into(),
        description: String::new(),
        provider_id: provider_id.into(),
        model: String::new(),
        system_prompt: "sp".into(),
        mcp_server_ids: vec![],
        builtin_tools: false,
        approval_policy: Default::default(),
        skill_ids: vec![],
        builtin_groups: vec![],
        workspace_root: None,
        reasoning_effort: Default::default(),
        visuals: Default::default(),
        enabled_server_tools: None,
        sticker_packs: None,
        session_mode: Default::default(),
        bot: Default::default(),
        created_at: 1,
        updated_at: 1,
    }
}

#[tokio::test]
async fn export_redacts_literals_and_keeps_env_refs() {
    let s = store().await;
    s.create_provider(&provider("p1", "Lit", "sk-literal"))
        .await
        .unwrap();
    s.create_provider(&provider("p2", "Env", "env:OPENAI_API_KEY"))
        .await
        .unwrap();
    let b = s.export_config(ExportOptions::default()).await.unwrap();
    assert_eq!(b.schema_version, SCHEMA_VERSION);
    assert!(b.memories.is_none());
    let lit = b.providers.iter().find(|p| p.id == "p1").unwrap();
    assert_eq!(lit.api_key.as_deref(), Some(REDACTED));
    assert_eq!(lit.extra_headers["X-Key"], REDACTED);
    let env = b.providers.iter().find(|p| p.id == "p2").unwrap();
    assert_eq!(env.api_key.as_deref(), Some("env:OPENAI_API_KEY"));

    let raw = s
        .export_config(ExportOptions {
            include_secrets: true,
            include_memories: true,
        })
        .await
        .unwrap();
    assert_eq!(
        raw.providers
            .iter()
            .find(|p| p.id == "p1")
            .unwrap()
            .api_key
            .as_deref(),
        Some("sk-literal")
    );
    assert_eq!(raw.memories, Some(vec![]));
}

#[tokio::test]
async fn round_trip_into_empty_store_and_dry_run_writes_nothing() {
    let src = store().await;
    src.create_provider(&provider("p1", "Main", "env:KEY"))
        .await
        .unwrap();
    src.create_preset(&preset("s1", "Coder", "p1"))
        .await
        .unwrap();
    src.set_budget_settings(&BudgetSettings {
        monthly_budget_usd: Some(20.0),
        ..Default::default()
    })
    .await
    .unwrap();
    let bundle = src.export_config(ExportOptions::default()).await.unwrap();
    let json = serde_json::to_string(&bundle).unwrap();

    let dst = store().await;
    let bundle: ConfigBundle = serde_json::from_str(&json).unwrap();
    let preview = dst
        .import_config(bundle.clone(), ConflictStrategy::Skip, true)
        .await
        .unwrap();
    assert_eq!(preview.counts.created, 2);
    assert_eq!(preview.counts.updated, 1);
    assert!(dst.get_provider("p1").await.is_err());

    dst.import_config(bundle, ConflictStrategy::Skip, false)
        .await
        .unwrap();
    assert!(dst.get_provider("p1").await.is_ok());
    assert_eq!(dst.list_presets().await.unwrap()[0].provider_id, "p1");
    assert_eq!(
        dst.budget_settings().await.unwrap().monthly_budget_usd,
        Some(20.0)
    );
}

#[tokio::test]
async fn conflicts_skip_overwrite_rename() {
    let s = store().await;
    s.create_provider(&provider("p1", "Main", "sk-keep"))
        .await
        .unwrap();
    let bundle = s.export_config(ExportOptions::default()).await.unwrap();
    let mut changed = bundle.clone();
    changed.providers.retain(|p| p.id == "p1");
    changed.providers[0].default_model = "new".into();
    changed.presets = vec![preset("s1", "Coder", "p1")];

    let r = s
        .import_config(changed.clone(), ConflictStrategy::Skip, false)
        .await
        .unwrap();
    assert_eq!(r.counts.skipped, 1);
    assert_eq!(s.get_provider("p1").await.unwrap().default_model, "m");

    s.import_config(changed.clone(), ConflictStrategy::Overwrite, false)
        .await
        .unwrap();
    let p = s.get_provider("p1").await.unwrap();
    assert_eq!(p.default_model, "new");
    // The redacted key kept the stored literal.
    assert_eq!(p.api_key.as_deref(), Some("sk-keep"));
    assert_eq!(p.extra_headers["X-Key"], "secret");

    let r = s
        .import_config(changed, ConflictStrategy::Rename, false)
        .await
        .unwrap();
    let providers = s.list_providers().await.unwrap();
    assert_eq!(
        providers
            .iter()
            .filter(|p| p.name.starts_with("Main"))
            .count(),
        2
    );
    let renamed = providers.iter().find(|p| p.name == "Main-2").unwrap();
    // A renamed provider has no secret to fall back on.
    assert_eq!(renamed.api_key, None);
    // The renamed preset points at the renamed provider.
    let presets = s.list_presets().await.unwrap();
    let coder2 = presets.iter().find(|p| p.name == "Coder-2").unwrap();
    assert_eq!(coder2.provider_id, renamed.id);
    assert!(
        r.items
            .iter()
            .any(|i| i.note.as_deref() == Some("renamed from Main"))
    );
}

#[tokio::test]
async fn invalid_bundle_and_failed_import_change_nothing() {
    let s = store().await;
    let mut b = s.export_config(ExportOptions::default()).await.unwrap();
    b.schema_version = 99;
    assert!(
        s.import_config(b, ConflictStrategy::Skip, false)
            .await
            .is_err()
    );

    // A write that fails midway rolls back the writes before it.
    let ops = vec![
        Op::InsertProvider(provider("p1", "A", "k")),
        Op::InsertProvider(provider("p1", "B", "k")),
    ];
    assert!(s.apply_import(ops).await.is_err());
    assert!(s.get_provider("p1").await.is_err());

    // A preset whose provider is missing is skipped; the rest still imports.
    let mut b = s.export_config(ExportOptions::default()).await.unwrap();
    let skill = |id: &str, name: &str| SkillRecord {
        id: id.into(),
        name: name.into(),
        description: "d".into(),
        body: "b".into(),
        allowed_tools: vec![],
        tags: vec![],
        invocation: Default::default(),
        version: 1,
        author: Default::default(),
        session_id: None,
        created_at: 1,
        updated_at: 1,
    };
    b.skills = vec![skill("k1", "ok-skill")];
    b.memories = Some(vec![MemoryRecord::new("m1", "t", "c", 1)]);
    b.presets = vec![preset("s1", "Broken", "p-missing")];
    let r = s
        .import_config(b, ConflictStrategy::Skip, false)
        .await
        .unwrap();
    assert!(
        r.items
            .iter()
            .any(|i| i.kind == ImportKind::Preset && i.action == ImportAction::Skip)
    );
    assert_eq!(s.list_skills().await.unwrap().len(), 1);
    assert_eq!(s.get_memory("m1").await.unwrap().title, "t");
}
