use std::sync::Arc;

use oort_agent::{LocalTool, Tool, ToolContext};
use oort_storage::SqliteSessionStore;
use oort_storage::project_docs::{STATUS_ERROR, STATUS_READY};
use oort_storage::projects::{NewProject, ProjectStore};
use serde_json::{Value, json};

use super::tools::{ReadProjectDoc, SearchProjectDocs};
use super::*;

const SPEC: &str = "# Auth Spec v2\n\nOverview.\n\n## Token Rotation\n\nSingle-use refresh token \
rotation MUST revoke the parent family on 401 replay.\n\n## 認証フロー\n\n認証フロー第3章: \
トークンの再利用を検出する。\n";

async fn setup() -> (Arc<SqliteSessionStore>, ProjectDocsScope) {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let project = store
        .create_project(NewProject {
            name: "Core".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let scope = ProjectDocsScope {
        store: store.clone(),
        project_id: project.id,
    };
    (store, scope)
}

async fn upload(scope: &ProjectDocsScope, name: &str, bytes: &[u8]) -> ProjectDocument {
    match ingest(
        scope.store.clone(),
        &scope.project_id,
        Upload {
            filename: name.into(),
            bytes: bytes.to_vec(),
            note_title: None,
        },
    )
    .await
    .unwrap()
    {
        Ingested::Started(doc, task) => {
            task.await.unwrap();
            scope
                .store
                .get_project_document(&scope.project_id, &doc.id)
                .await
                .unwrap()
        }
        Ingested::Duplicate(_) => panic!("unexpected duplicate"),
    }
}

fn ctx() -> ToolContext {
    ToolContext::new("call-1", tokio_util::sync::CancellationToken::new())
}

fn parse(out: oort_agent::ToolOutput) -> Value {
    serde_json::from_str(&out.content).unwrap()
}

#[tokio::test]
async fn upload_indexes_dedups_and_reports_errors() {
    let (_store, scope) = setup().await;
    let doc = upload(&scope, "auth-spec-v2.md", SPEC.as_bytes()).await;
    assert_eq!(doc.status, STATUS_READY);
    assert_eq!(doc.title, "Auth Spec v2");
    assert_eq!(doc.kind, "markdown");
    assert!(doc.chunk_count >= 3);

    let again = ingest(
        scope.store.clone(),
        &scope.project_id,
        Upload {
            filename: "copy.md".into(),
            bytes: SPEC.as_bytes().to_vec(),
            note_title: None,
        },
    )
    .await
    .unwrap();
    assert!(matches!(again, Ingested::Duplicate(d) if d.id == doc.id));

    let bad = upload(&scope, "scan.pdf", b"%PDF-1.4 garbage").await;
    assert_eq!(bad.status, STATUS_ERROR);
    assert!(bad.error_message.is_some());

    let too_big = ingest(
        scope.store.clone(),
        &scope.project_id,
        Upload {
            filename: "big.txt".into(),
            bytes: vec![b'a'; MAX_DOCUMENT_BYTES + 1],
            note_title: None,
        },
    )
    .await;
    assert!(too_big.is_err());
}

#[tokio::test]
async fn tools_search_and_read_within_the_project() {
    let (_store, scope) = setup().await;
    let doc = upload(&scope, "auth-spec-v2.md", SPEC.as_bytes()).await;

    let search = SearchProjectDocs {
        scope: Some(scope.clone()),
    };
    assert!(search.is_read_only());
    let out = parse(
        search
            .run(json!({"query": "token rotation"}), ctx())
            .await
            .unwrap(),
    );
    assert_eq!(out["hits"][0]["locator"], "## Token Rotation");
    assert_eq!(out["hits"][0]["document_id"], doc.id.as_str());

    // Filtered by filename, CJK query.
    let out = parse(
        search
            .run(
                json!({"query": "トークン", "document_id": "auth-spec-v2.md"}),
                ctx(),
            )
            .await
            .unwrap(),
    );
    assert_eq!(out["hits"][0]["locator"], "## 認証フロー");

    let read = ReadProjectDoc {
        scope: Some(scope.clone()),
    };
    let out = parse(
        read.run(
            json!({"document_id": doc.id, "chunk_start": 0, "chunk_count": 1}),
            ctx(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(out["chunks"].as_array().unwrap().len(), 1);
    assert_eq!(out["next_chunk_start"], 1);
    assert!(
        read.run(json!({"document_id": doc.id, "chunk_start": 999}), ctx())
            .await
            .is_err()
    );

    // Another project's scope sees nothing.
    let other = SearchProjectDocs {
        scope: Some(ProjectDocsScope {
            store: scope.store.clone(),
            project_id: "other".into(),
        }),
    };
    let out = parse(
        other
            .run(json!({"query": "rotation"}), ctx())
            .await
            .unwrap(),
    );
    assert_eq!(out["total_hits"], 0);
}

#[tokio::test]
async fn manifest_and_doc_mentions() {
    let (_store, scope) = setup().await;
    let doc = upload(&scope, "auth-spec-v2.md", SPEC.as_bytes()).await;
    let docs = scope
        .store
        .list_project_documents(&scope.project_id)
        .await
        .unwrap();
    let manifest = manifest_section(&docs).unwrap();
    assert!(manifest.contains(&doc.id));
    assert!(manifest.contains("auth-spec-v2.md \"Auth Spec v2\" (markdown,"));
    assert!(manifest.contains(tools::SEARCH_PROJECT_DOCS));
    // Deterministic for the frozen prompt.
    assert_eq!(manifest_section(&docs).unwrap(), manifest);
    assert!(manifest_section(&[]).is_none());

    let pointer = render_doc_mention(&scope, "auth-spec-v2.md", true)
        .await
        .unwrap();
    assert!(pointer.starts_with("<referenced_project_doc id="));
    assert!(pointer.contains("- ## Token Rotation"));
    assert!(!pointer.contains("MUST revoke"));

    let inline = render_doc_mention(&scope, &doc.id, false).await.unwrap();
    assert!(inline.contains("MUST revoke"));

    assert!(
        render_doc_mention(&scope, "missing.md", true)
            .await
            .is_err()
    );

    let entries = mention_entries(scope.store.as_ref(), &scope.project_id, "@doc:auth", 10).await;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].path, "doc:auth-spec-v2.md");
    assert_eq!(entries[0].kind, "project_doc");
    assert!(
        mention_entries(scope.store.as_ref(), &scope.project_id, "zzz", 10)
            .await
            .is_empty()
    );
}
