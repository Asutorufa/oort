use crate::SqliteSessionStore;
use crate::library::*;

async fn mem_store() -> SqliteSessionStore {
    SqliteSessionStore::connect("sqlite::memory:")
        .await
        .expect("in-memory sqlite")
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
            section_id: None,
            parent_id: None,
            title: "Sync Engine Spec".into(),
            kind: "markdown".into(),
            content: "# Sync Engine\n\n- Step 1: queue\n- Step 2: flush".into(),
            pinned: true,
            tags: vec!["architecture".into(), "sync".into()],
            source_session_id: None,
            source_canvas_id: None,
            source_bot_id: None,
            author_kind: "user".into(),
            summary: "initial".into(),
            state_json: None,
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
            section_id: None,
            parent_id: Some(item.summary.id.clone()),
            title: "State Diagram".into(),
            kind: "mermaid".into(),
            content: "flowchart LR\nA-->B".into(),
            pinned: false,
            tags: vec![],
            source_session_id: None,
            source_canvas_id: None,
            source_bot_id: None,
            author_kind: "user".into(),
            summary: String::new(),
            state_json: None,
        })
        .await
        .unwrap();
    assert_eq!(
        child.summary.parent_id.as_deref(),
        Some(item.summary.id.as_str())
    );

    let grandchild = store
        .create_library_item(CreateLibraryItemRequest {
            section_id: None,
            parent_id: Some(child.summary.id.clone()),
            title: "Too Deep".into(),
            kind: "markdown".into(),
            content: "nope".into(),
            pinned: false,
            tags: vec![],
            source_session_id: None,
            source_canvas_id: None,
            source_bot_id: None,
            author_kind: "user".into(),
            summary: String::new(),
            state_json: None,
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
                section_id: None,
                parent_id: None,
                title: format!("Note {i}"),
                kind: "markdown".into(),
                content: format!("Body {i}"),
                pinned: i == 0,
                tags: vec![],
                source_session_id: None,
                source_canvas_id: None,
                source_bot_id: None,
                author_kind: "user".into(),
                summary: String::new(),
                state_json: None,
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
