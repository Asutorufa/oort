//! Integration tests for the project-level knowledge base (#109): REST upload and indexing,
//! test search, the frozen `<documents>` manifest, the knowledge tools and `@doc` mentions.

mod common;

use std::sync::Arc;
use std::time::Duration;

use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

const SPEC: &str = "# Auth Spec v2\n\n## Token Rotation\n\nSingle-use refresh token rotation \
MUST revoke the parent family on 401 replay.\n\n## 認証フロー\n\n認証フロー第3章: トークンの再利用。\n";

async fn wait_ready(srv: &common::Server, project: &str) -> Value {
    for _ in 0..250 {
        let list = srv.get(&format!("/projects/{project}/documents")).await;
        let docs = list["documents"].as_array().unwrap();
        if !docs.is_empty() && docs.iter().all(|d| d["status"] != "indexing") {
            return list;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("documents never finished indexing");
}

async fn upload(
    srv: &common::Server,
    project: &str,
    name: &str,
    body: &str,
    query: &str,
) -> reqwest::Response {
    let form = reqwest::multipart::Form::new().part(
        "files",
        reqwest::multipart::Part::bytes(body.as_bytes().to_vec()).file_name(name.to_string()),
    );
    reqwest::Client::new()
        .post(format!("{}/projects/{project}/documents{query}", srv.base))
        .multipart(form)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn knowledge_base_upload_search_manifest_tools_and_mentions() {
    let tmp = common::temp_dir("project-knowledge");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let srv = common::Server::start(store, &tmp, vec![]).await;

    let project = srv
        .ok(
            "POST",
            "/projects",
            Some(json!({ "name": "Oort Core", "default_provider_id": "mock" })),
        )
        .await["id"]
        .as_str()
        .unwrap()
        .to_string();

    // A project without documents gets no knowledge tools.
    let plain = srv
        .create(json!({ "project_id": project, "builtin_tools": true }))
        .await;
    let d = srv.get(&format!("/sessions/{plain}")).await;
    assert!(
        !common::tool_names(&d)
            .iter()
            .any(|n| n == "search_project_docs")
    );

    // Upload (multipart), duplicate, secret-looking name, and a note.
    let r = upload(&srv, &project, "auth-spec-v2.md", SPEC, "").await;
    assert_eq!(r.status(), 202, "{}", r.text().await.unwrap());
    let r: Value = upload(&srv, &project, "copy.md", SPEC, "")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(r["duplicates"].as_array().unwrap().len(), 1);
    let r = upload(&srv, &project, ".env", "TOKEN=x", "").await;
    assert_eq!(r.status(), 409);
    let r = upload(&srv, &project, ".env", "TOKEN=x", "?allow_secrets=1").await;
    assert_eq!(r.status(), 202);
    srv.ok(
        "POST",
        &format!("/projects/{project}/documents/notes"),
        Some(
            json!({ "title": "Meeting notes", "content": "Decided to keep webhook retries at 5." }),
        ),
    )
    .await;

    let list = wait_ready(&srv, &project).await;
    let docs = list["documents"].as_array().unwrap();
    assert_eq!(docs.len(), 3);
    assert!(docs.iter().all(|d| d["status"] == "ready"), "{list}");
    assert_eq!(list["usage"]["documents"], 3);
    assert!(list["limits"]["max_document_bytes"].as_u64().unwrap() > 0);
    let spec = docs
        .iter()
        .find(|d| d["filename"] == "auth-spec-v2.md")
        .unwrap();
    let spec_id = spec["id"].as_str().unwrap().to_string();
    let note = docs.iter().find(|d| d["kind"] == "note").unwrap();
    assert_eq!(note["filename"], "meeting-notes.md");
    assert_eq!(note["title"], "Meeting notes");

    // Dry-run search, with a CJK query.
    let res = srv
        .ok(
            "POST",
            &format!("/projects/{project}/documents/search"),
            Some(json!({ "query": "トークン" })),
        )
        .await;
    assert_eq!(res["hits"][0]["locator"], "## 認証フロー");
    assert!(!res["hits"][0]["highlights"].as_array().unwrap().is_empty());

    // Preview of the indexed chunks.
    let page = srv
        .get(&format!("/projects/{project}/documents/{spec_id}/chunks"))
        .await;
    assert_eq!(page["document"]["id"], spec_id.as_str());
    assert!(!page["chunks"].as_array().unwrap().is_empty());

    // `@doc` autocomplete in a project session.
    let sid = srv
        .create(json!({
            "project_id": project,
            "builtin_tools": true,
            "mentioned_files": ["doc:auth-spec-v2.md"],
            "message": "How do we handle 401 refresh token replay?"
        }))
        .await;
    let d = srv
        .wait_for(&sid, |d| {
            common::status(d) == "idle" && common::raw_len(d) >= 2
        })
        .await;
    let tools = common::tool_names(&d);
    assert!(
        tools.iter().any(|n| n == "search_project_docs"),
        "{tools:?}"
    );
    assert!(tools.iter().any(|n| n == "read_project_doc"), "{tools:?}");
    let prompt = d["system_prompt"].as_str().unwrap();
    assert!(prompt.contains("<documents>"), "{prompt}");
    assert!(prompt.contains(&spec_id));
    assert!(
        !prompt.contains("MUST revoke"),
        "contents never enter the prompt"
    );
    let first_user = common::text_of(&d["raw"][0]);
    assert!(
        first_user.contains("<referenced_project_doc"),
        "{first_user}"
    );
    assert!(first_user.contains("## Token Rotation"));

    let files = srv.get(&format!("/sessions/{sid}/files?q=doc:auth")).await;
    let doc_entries: Vec<&Value> = files
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == "project_doc")
        .collect();
    assert_eq!(doc_entries.len(), 1);
    assert_eq!(doc_entries[0]["path"], "doc:auth-spec-v2.md");

    // Deleting removes it from search.
    srv.ok(
        "DELETE",
        &format!("/projects/{project}/documents/{spec_id}"),
        None,
    )
    .await;
    let res = srv
        .ok(
            "POST",
            &format!("/projects/{project}/documents/search"),
            Some(json!({ "query": "rotation" })),
        )
        .await;
    assert!(res["hits"].as_array().unwrap().is_empty());

    srv.stop().await;
    let _ = std::fs::remove_dir_all(&tmp);
}
