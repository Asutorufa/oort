use std::sync::Arc;

use oort_storage::SqliteSessionStore;
use serde_json::json;

use super::common::*;
use super::{add_agent_with, ask, assistant_text};

#[tokio::test]
async fn out_of_workspace_text_file_links_become_attachments_while_workspace_links_stay() {
    let ws = temp_dir("acp-localfile-ws");
    let outside = temp_dir("acp-localfile-out");
    let inside_file = ws.join("inside.go");
    let outside_file = outside.join("probe.go");
    std::fs::write(&inside_file, "package main\nfunc inside() {}\n").unwrap();
    std::fs::write(&outside_file, "package main\nfunc probe() {}\n").unwrap();

    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(&s, json!({}), json!({})).await;
    let prompt = format!(
        "in: [inside]({}) out: [probe]({}:2) missing: [gone](/nowhere/nope.go)",
        inside_file.display(),
        outside_file.display()
    );
    let (id, _) = ask(&s, &agent, &ws, &prompt, vec![]).await;
    let d = s.get(&format!("/sessions/{id}")).await;
    let text = assistant_text(&d);
    // In-workspace link stays as a local path for the Workbench.
    assert!(
        text.contains(&format!("[inside]({})", inside_file.display())),
        "{text}"
    );
    // Missing file link is untouched.
    assert!(text.contains("[gone](/nowhere/nope.go)"), "{text}");
    // Out-of-workspace text file is snapshotted as an attachment with #L2 preserved.
    assert!(
        !text.contains(&outside_file.display().to_string()),
        "{text}"
    );
    let target = text
        .split("[probe](")
        .nth(1)
        .and_then(|rest| rest.split(')').next())
        .expect("probe link");
    assert!(target.starts_with("/api/attachments/"), "{target}");
    assert!(target.ends_with("?inline=1#L2"), "{target}");
    let att_id = target
        .strip_prefix("/api/attachments/")
        .unwrap()
        .split('?')
        .next()
        .unwrap();
    let r = s.send("GET", &format!("/attachments/{att_id}"), None).await;
    assert_eq!(r.status(), 200);
    assert!(
        r.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .contains("probe.go"),
        "{:?}",
        r.headers()["content-disposition"]
    );
    s.stop().await;
}
