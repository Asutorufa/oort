//! Integration tests for `/api/desktop` and `/api/desktop/probe` (#115).

mod common;

use axum::http::StatusCode;
use serde_json::{Value, json};

#[tokio::test]
async fn desktop_settings_get_put_and_probe() {
    let app = common::TestApp::new().await;

    let (status, body): (StatusCode, Value) = app.get("/api/desktop").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["settings"]["tray_mode"], "auto");
    assert_eq!(body["settings"]["background_mode"], true);
    assert_eq!(body["settings"]["launch_at_login"], false);
    assert_eq!(body["settings"]["open_browser_on_launch"], false);
    assert_eq!(body["snapshot"]["state"], "idle");
    assert!(body["probe"]["platform"].is_string());

    let (status, updated): (StatusCode, Value) = app
        .put(
            "/api/desktop",
            json!({
                "tray_mode": "off",
                "background_mode": false,
                "launch_at_login": false,
                "open_browser_on_launch": true
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["settings"]["tray_mode"], "off");
    assert_eq!(updated["settings"]["background_mode"], false);
    assert_eq!(updated["settings"]["open_browser_on_launch"], true);
    assert_eq!(updated["runtime"]["effective_mode"], "off");

    let (status, probed): (StatusCode, Value) = app.post("/api/desktop/probe", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert!(probed["probe"]["signals"].is_array());
}
