//! Pinned and archived sessions in `GET`/`PATCH /api/sessions`.

mod common;

use std::sync::Arc;

use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

fn ids(list: &Value) -> Vec<&str> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn pinned_sessions_sort_first_and_archived_ones_are_hidden() {
    let dir = temp_dir("organize");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let server = Server::start(store, &dir, vec![]).await;
    let a = server
        .create(json!({ "provider_id": "mock", "title": "a" }))
        .await;
    let b = server
        .create(json!({ "provider_id": "mock", "title": "b" }))
        .await;
    let c = server
        .create(json!({ "provider_id": "mock", "title": "c" }))
        .await;

    let before = server.get(&format!("/sessions/{a}")).await;
    let patched = server
        .ok(
            "PATCH",
            &format!("/sessions/{a}"),
            Some(json!({ "pinned": true })),
        )
        .await;
    assert_eq!(patched["pinned"], true);
    assert_eq!(patched["archived"], false);
    assert_eq!(
        patched["updated_at"], before["updated_at"],
        "organizing is not activity"
    );
    assert_eq!(ids(&server.get("/sessions").await)[0], a);

    server
        .ok(
            "PATCH",
            &format!("/sessions/{b}"),
            Some(json!({ "archived": true })),
        )
        .await;
    let default = server.get("/sessions").await;
    assert_eq!(ids(&default), [a.as_str(), c.as_str()]);
    let only = server.get("/sessions?archived=true").await;
    assert_eq!(ids(&only), [b.as_str()]);
    let all = server.get("/sessions?include_archived=true").await;
    assert_eq!(ids(&all).len(), 3);

    // One flag at a time: restoring leaves the pin alone.
    for body in [json!({ "archived": true }), json!({ "archived": false })] {
        server
            .ok("PATCH", &format!("/sessions/{a}"), Some(body))
            .await;
    }
    let restored = server.get(&format!("/sessions/{a}")).await;
    assert_eq!(restored["pinned"], true);
    assert_eq!(restored["archived"], false);

    let missing = server
        .send("PATCH", "/sessions/nope", Some(json!({ "pinned": true })))
        .await;
    assert_eq!(missing.status(), 404);
    server.stop().await;
}

#[tokio::test]
async fn sessions_are_listed_in_pages_and_groups() {
    let dir = temp_dir("paging");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let server = Server::start(store, &dir, vec![]).await;
    let project = server
        .ok("POST", "/projects", Some(json!({ "name": "P" })))
        .await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let mut in_project = Vec::new();
    for i in 0..3 {
        in_project.push(
            server
                .create(json!({ "provider_id": "mock", "title": format!("p{i}"), "project_id": project }))
                .await,
        );
    }
    let loose = server
        .create(json!({ "provider_id": "mock", "title": "loose" }))
        .await;

    let base = format!("/sessions?paged=true&limit=2&project_id={project}");
    let first = server.get(&base).await;
    assert_eq!(first["total"], 3);
    assert_eq!(first["has_more"], true);
    let cursor = first["next_cursor"].as_str().unwrap();
    let second = server.get(&format!("{base}&cursor={cursor}")).await;
    assert_eq!(second["has_more"], false);
    assert!(second.get("next_cursor").is_none());
    let mut paged = ids(&first["items"]);
    paged.extend(ids(&second["items"]));
    paged.sort_unstable();
    in_project.sort_unstable();
    assert_eq!(paged, in_project);

    // Without `paged` the answer stays a plain list, with the same filters.
    let standalone = server.get("/sessions?standalone=true").await;
    assert_eq!(ids(&standalone), [loose.as_str()]);
    assert_eq!(ids(&server.get("/sessions?q=P1").await).len(), 1);
    for bad in [
        "/sessions?cursor=zzz".to_string(),
        format!("/sessions?standalone=true&project_id={project}"),
        "/sessions/groups?by=recent".to_string(),
    ] {
        assert_eq!(server.send("GET", &bad, None).await.status(), 400, "{bad}");
    }

    let groups = server.get("/sessions/groups?by=project&limit=1").await;
    assert_eq!(
        groups["groups"],
        json!([{ "key": "", "total": 1 }, { "key": project, "total": 3 }])
    );
    assert_eq!(groups["archived_total"], 0);
    assert_eq!(ids(&groups["items"]).len(), 2);
    let all = in_project.join(",");
    let groups = server
        .get(&format!(
            "/sessions/groups?by=project&limit=1&include={all}"
        ))
        .await;
    assert_eq!(ids(&groups["items"]).len(), 4);
    let recent = server
        .get("/sessions/groups?by=recent&today=0&yesterday=-1&last7=-2")
        .await;
    assert_eq!(recent["groups"], json!([{ "key": "today", "total": 4 }]));
    server.stop().await;
}
