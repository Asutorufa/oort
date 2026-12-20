//! Integration tests for `/api/desktop` and `/api/desktop/probe` (#115).

mod common;

use std::sync::Arc;

use oort_storage::SqliteSessionStore;
use serde_json::json;

#[tokio::test]
async fn desktop_settings_get_put_and_probe() {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let ws = common::temp_dir("desktop");
    let srv = common::Server::start(store, &ws, vec![]).await;

    let body = srv.get("/desktop").await;
    assert_eq!(body["settings"]["tray_mode"], "auto");
    assert_eq!(body["settings"]["background_mode"], true);
    assert_eq!(body["settings"]["launch_at_login"], false);
    assert_eq!(body["settings"]["open_browser_on_launch"], false);
    assert_eq!(body["snapshot"]["state"], "idle");
    assert!(body["probe"]["platform"].is_string());

    let updated = srv
        .ok(
            "PUT",
            "/desktop",
            Some(json!({
                "tray_mode": "off",
                "background_mode": false,
                "launch_at_login": false,
                "open_browser_on_launch": true
            })),
        )
        .await;
    assert_eq!(updated["settings"]["tray_mode"], "off");
    assert_eq!(updated["settings"]["background_mode"], false);
    assert_eq!(updated["settings"]["open_browser_on_launch"], true);
    assert_eq!(updated["runtime"]["effective_mode"], "off");

    // Saved settings survive a fresh read.
    assert_eq!(srv.get("/desktop").await["settings"]["tray_mode"], "off");

    // The view mode (#255) is unset until chosen, saved on its own, and kept by the tray form.
    assert!(
        srv.get("/desktop").await["settings"]
            .get("ui_mode")
            .is_none()
    );
    let mode = srv
        .ok(
            "PUT",
            "/desktop/ui-mode",
            Some(json!({ "ui_mode": "everyday" })),
        )
        .await;
    assert_eq!(mode["ui_mode"], "everyday");
    srv.ok(
        "PUT",
        "/desktop",
        Some(json!({ "tray_mode": "off", "background_mode": false })),
    )
    .await;
    let after = srv.get("/desktop").await;
    assert_eq!(after["settings"]["ui_mode"], "everyday");
    assert_eq!(after["settings"]["tray_mode"], "off");

    let probed = srv.ok("POST", "/desktop/probe", Some(json!({}))).await;
    assert!(probed["probe"]["signals"].is_array());

    srv.stop().await;
}
