use oort_agent::{AgentState, FrozenToolset, LocalToolExecutor, NewSession, SessionStore};
use oort_llm::Message;

use crate::SqliteSessionStore;
use crate::library::*;

async fn mem_store() -> SqliteSessionStore {
    SqliteSessionStore::connect("sqlite::memory:")
        .await
        .expect("in-memory sqlite")
}

fn page(title: &str, kind: &str, content: &str) -> CreateLibraryItemRequest {
    CreateLibraryItemRequest {
        section_id: None,
        parent_id: None,
        title: title.into(),
        kind: kind.into(),
        content: content.into(),
        pinned: false,
        tags: vec![],
        source_session_id: None,
        source_canvas_id: None,
        source_bot_id: None,
        author_kind: "user".into(),
        summary: String::new(),
        state_json: None,
    }
}

async fn found(store: &SqliteSessionStore, query: &str) -> Vec<String> {
    store
        .search_library_items(query, None, None, None, 10)
        .await
        .unwrap()
        .into_iter()
        .map(|hit| hit.item.title)
        .collect()
}

#[tokio::test]
async fn inbox_seeded_and_hierarchy_crud() {
    let store = mem_store().await;
    let tree = store.library_tree().await.unwrap();
    assert_eq!(tree.notebooks.len(), 1);
    assert!(tree.notebooks[0].notebook.is_inbox);
    assert_eq!(tree.notebooks[0].sections[0].id, INBOX_SECTION_ID);

    let nb = store
        .create_library_notebook(CreateNotebookRequest {
            name: "Work".into(),
            icon: "briefcase".into(),
            color: "#10b981".into(),
            project_id: None,
        })
        .await
        .unwrap();
    assert_eq!(nb.sections.len(), 1);

    let sec = store
        .create_library_section(CreateSectionRequest {
            notebook_id: nb.notebook.id.clone(),
            name: "Design Docs".into(),
            color: "#3b82f6".into(),
        })
        .await
        .unwrap();

    // ensure_notebook_and_section finds existing case-insensitively.
    let resolved = store
        .ensure_notebook_and_section(Some("work"), Some("design docs"))
        .await
        .unwrap();
    assert_eq!(resolved, sec.id);

    // Inbox cannot be deleted.
    assert!(
        store
            .delete_library_notebook(INBOX_NOTEBOOK_ID)
            .await
            .is_err()
    );
    assert!(
        store
            .delete_library_section(INBOX_SECTION_ID)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn item_lifecycle_patch_append_lock_and_subpage_limit() {
    let store = mem_store().await;
    let item = store
        .create_library_item(CreateLibraryItemRequest {
            pinned: true,
            tags: vec!["architecture".into(), "sync".into()],
            summary: "initial".into(),
            ..page(
                "Sync Engine Spec",
                "markdown",
                "# Sync Engine\n\n- Step 1: queue\n- Step 2: flush",
            )
        })
        .await
        .unwrap();
    assert_eq!(item.summary.current_version, 1);

    // Agent cannot overwrite user-edited item without user_requested=true.
    let err = store
        .update_library_item(
            &item.summary.id,
            UpdateLibraryItemRequest {
                append: Some("- Step 3: retry".into()),
                author_kind: "agent".into(),
                user_requested: false,
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, LibraryError::Conflict(_)));

    // Agent patch with user_requested=true succeeds and creates v2.
    let v2 = store
        .update_library_item(
            &item.summary.id,
            UpdateLibraryItemRequest {
                patches: Some(vec![LibraryPatch {
                    search: "- Step 2: flush".into(),
                    replace: "- Step 2: flush (batched)".into(),
                }]),
                base_version: Some(1),
                author_kind: "agent".into(),
                user_requested: true,
                summary: "clarify batching".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(v2.summary.current_version, 2);
    assert!(v2.content.contains("flush (batched)"));

    // Stale base_version is rejected.
    let stale = store
        .update_library_item(
            &item.summary.id,
            UpdateLibraryItemRequest {
                append: Some("- Step 3".into()),
                base_version: Some(1),
                author_kind: "agent".into(),
                user_requested: true,
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(stale, LibraryError::Conflict(_)));

    // Append creates v3.
    let v3 = store
        .update_library_item(
            &item.summary.id,
            UpdateLibraryItemRequest {
                append: Some("- Step 3: retry".into()),
                base_version: Some(2),
                author_kind: "agent".into(),
                user_requested: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(v3.summary.current_version, 3);
    assert!(v3.content.ends_with("- Step 3: retry"));

    // Sub-page depth is capped at 1.
    let child = store
        .create_library_item(CreateLibraryItemRequest {
            parent_id: Some(item.summary.id.clone()),
            ..page("State Diagram", "mermaid", "flowchart LR\nA-->B")
        })
        .await
        .unwrap();
    assert_eq!(
        child.summary.parent_id.as_deref(),
        Some(item.summary.id.as_str())
    );

    let grandchild = store
        .create_library_item(CreateLibraryItemRequest {
            parent_id: Some(child.summary.id.clone()),
            ..page("Too Deep", "markdown", "nope")
        })
        .await
        .unwrap_err();
    assert!(matches!(grandchild, LibraryError::Invalid(_)));

    // Restore v1 creates v4.
    let restored = store
        .restore_library_version(&item.summary.id, 1)
        .await
        .unwrap();
    assert_eq!(restored.summary.current_version, 4);
    assert!(!restored.content.contains("batched"));

    // FTS5 trigram search works for CJK and English, and short queries fall back to LIKE.
    let hits = store
        .search_library_items("Sync Engine", None, None, None, 10)
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].item.id, item.summary.id);

    let short_hits = store
        .search_library_items("Sy", None, None, None, 10)
        .await
        .unwrap();
    assert_eq!(short_hits.len(), 1);

    // State JSON persistence for micro-apps.
    store
        .save_library_item_state(&item.summary.id, r#"{"count":42}"#)
        .await
        .unwrap();
    let loaded = store.get_library_item(&item.summary.id).await.unwrap();
    assert_eq!(loaded.state_json.as_deref(), Some(r#"{"count":42}"#));
}

#[tokio::test]
async fn keyset_pagination_and_user_edit_coalescing() {
    let store = mem_store().await;
    for i in 0..5 {
        store
            .create_library_item(CreateLibraryItemRequest {
                pinned: i == 0,
                ..page(&format!("Note {i}"), "markdown", &format!("Body {i}"))
            })
            .await
            .unwrap();
    }

    let p1 = store
        .list_library_items(LibraryListQuery {
            limit: 2,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(p1.items.len(), 2);
    assert!(p1.has_more);
    assert!(p1.items[0].pinned);

    let p2 = store
        .list_library_items(LibraryListQuery {
            cursor: p1.next_cursor.clone(),
            limit: 2,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(p2.items.len(), 2);
    assert!(p2.has_more);

    let p3 = store
        .list_library_items(LibraryListQuery {
            cursor: p2.next_cursor.clone(),
            limit: 2,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(p3.items.len(), 1);
    assert!(!p3.has_more);

    // Consecutive user edits within coalesce window keep version at 1.
    let target_id = p1.items[0].id.clone();
    let edited = store
        .update_library_item(
            &target_id,
            UpdateLibraryItemRequest {
                content: Some("Updated body within window".into()),
                author_kind: "user".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(edited.summary.current_version, 1);
    assert_eq!(edited.content, "Updated body within window");
}

#[tokio::test]
async fn search_follows_edits_and_deletes() {
    let store = mem_store().await;
    let item = store
        .create_library_item(page("買い物メモ", "markdown", "牛乳とパンを買う"))
        .await
        .unwrap();
    let id = item.summary.id.as_str();
    store
        .create_library_item(page("Daily log", "markdown", "shopping: 100% done"))
        .await
        .unwrap();
    // A title match outranks a body match.
    store
        .create_library_item(page("Shopping plan", "markdown", "notes for later"))
        .await
        .unwrap();
    assert_eq!(
        found(&store, "shopping").await,
        ["Shopping plan", "Daily log"]
    );

    // `%` and `_` are plain characters in a short query.
    assert_eq!(found(&store, "0%").await, ["Daily log"]);
    assert!(found(&store, "_").await.is_empty());

    let update = |req: UpdateLibraryItemRequest| store.update_library_item(id, req);
    let renamed = update(UpdateLibraryItemRequest {
        title: Some("週末の予定".into()),
        ..Default::default()
    })
    .await
    .unwrap();
    assert_eq!(renamed.content, "牛乳とパンを買う");
    assert!(found(&store, "買い物メモ").await.is_empty());
    assert_eq!(found(&store, "週末の").await, ["週末の予定"]);
    assert_eq!(found(&store, "牛乳と").await, ["週末の予定"]);

    update(UpdateLibraryItemRequest {
        content: Some("映画を観る".into()),
        ..Default::default()
    })
    .await
    .unwrap();
    assert!(found(&store, "牛乳と").await.is_empty());
    assert_eq!(found(&store, "映画を").await, ["週末の予定"]);

    store.delete_library_item(id).await.unwrap();
    assert!(found(&store, "映画を").await.is_empty());

    // Rows of cascaded deletes leave the index as well.
    let section = store
        .ensure_notebook_and_section(Some("Trips"), None)
        .await
        .unwrap();
    store
        .create_library_item(CreateLibraryItemRequest {
            section_id: Some(section.clone()),
            ..page("京都旅行", "markdown", "清水寺")
        })
        .await
        .unwrap();
    let tree = store.library_tree().await.unwrap();
    let trips = tree
        .notebooks
        .iter()
        .find(|n| n.sections.iter().any(|s| s.id == section))
        .unwrap();
    store
        .delete_library_notebook(&trips.notebook.id)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM library_items_fts")
        .fetch_one(&store.read_pool)
        .await
        .unwrap();
    assert_eq!(left, 2);
}

#[tokio::test]
async fn unchanged_content_adds_no_version_and_a_kind_change_keeps_the_body() {
    let store = mem_store().await;
    let item = store
        .create_library_item(page("Chart", "html", "<p>hello</p>"))
        .await
        .unwrap();
    let same = store
        .update_library_item(
            &item.summary.id,
            UpdateLibraryItemRequest {
                content: Some("<p>hello</p>".into()),
                author_kind: "agent".into(),
                user_requested: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(same.summary.current_version, 1);
    assert_eq!(same.summary.updated_by, "user");

    let kind = |kind: &str| UpdateLibraryItemRequest {
        kind: Some(kind.into()),
        ..Default::default()
    };
    let md = store
        .update_library_item(&item.summary.id, kind("markdown"))
        .await
        .unwrap();
    assert_eq!(md.summary.kind, "markdown");
    assert_eq!(md.summary.excerpt, "<p>hello</p>");
    assert_eq!(md.content, "<p>hello</p>");
    assert_eq!(md.summary.current_version, 1);
    assert!(
        store
            .update_library_item(&item.summary.id, kind("pdf"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn recent_canvases_count_versions_and_end_with_their_session() {
    let store = mem_store().await;
    let tools = FrozenToolset::freeze(&LocalToolExecutor::new()).unwrap();
    let state = AgentState::with_tools("sys", vec![Message::user("hi")], &tools);
    let session = NewSession {
        id: Some("s1".into()),
        title: "Chat".into(),
        title_source: Default::default(),
        provider: "mock".into(),
        model: "m".into(),
        config: Default::default(),
        approval_policy: Default::default(),
        lineage: Default::default(),
        reasoning_effort: Default::default(),
        enabled_server_tools: None,
        session_mode: Default::default(),
    };
    store.create_session(session, &state).await.unwrap();
    let commit = |title: &str, kind: Option<&str>| {
        store.upsert_session_canvas_index(UpsertSessionCanvasIndex {
            session_id: "s1".into(),
            canvas_id: "c1".into(),
            title: title.into(),
            kind: kind.map(str::to_string),
            bot_id: None,
        })
    };
    commit("Flow", Some("mermaid")).await.unwrap();
    commit("Flow 2", None).await.unwrap();
    // Two pages saved from one canvas still list it once.
    for title in ["Copy A", "Copy B"] {
        store
            .create_library_item(CreateLibraryItemRequest {
                source_session_id: Some("s1".into()),
                source_canvas_id: Some("c1".into()),
                ..page(title, "mermaid", "graph LR")
            })
            .await
            .unwrap();
    }
    let recent = store.list_recent_canvases(10).await.unwrap();
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].title, "Flow 2");
    assert_eq!(recent[0].kind, "mermaid");
    assert_eq!(recent[0].latest_version, 2);
    assert!(recent[0].library_item_id.is_some());

    store.delete_session("s1").await.unwrap();
    assert_eq!(store.library_tree().await.unwrap().recent_canvases_count, 0);
}
