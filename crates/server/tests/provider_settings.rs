//! Provider generation defaults, the thinking level (provider → preset → session, changeable
//! mid-conversation) and model listing.

mod common;

use std::sync::Arc;

use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

async fn server(tag: &str) -> Server {
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    Server::start(store, &temp_dir(tag), vec![]).await
}

async fn mock_id(s: &Server) -> String {
    let p = s.get("/providers").await;
    p.as_array()
        .unwrap()
        .iter()
        .find(|p| p["kind"] == "mock")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// The parameters of the latest request, as echoed by the mock model.
async fn params(s: &Server, id: &str) -> Value {
    let before = s.get(&format!("/sessions/{id}")).await["raw"]
        .as_array()
        .unwrap()
        .len();
    s.steer(id, "!params").await;
    let d = s
        .wait_for(id, |d| {
            d["raw"].as_array().unwrap().len() >= before + 2 && d["status"] == "idle"
        })
        .await;
    let last = d["raw"].as_array().unwrap().last().unwrap().clone();
    let text = last["content"][0]["text"].as_str().unwrap().to_string();
    serde_json::from_str(&text).unwrap()
}

#[tokio::test]
async fn provider_defaults_round_trip_and_are_validated() {
    let s = server("prov-defaults").await;
    let pid = mock_id(&s).await;
    let p = s.get(&format!("/providers/{pid}")).await;
    assert_eq!(
        p["defaults"],
        json!({ "reasoning_effort": "default", "temperature": null, "max_output_tokens": null,
                "context_window": null, "timeout_secs": 120 })
    );
    let defaults = json!({ "reasoning_effort": "high", "temperature": 0.25, "max_output_tokens": 2048,
                           "context_window": 64000, "timeout_secs": 60 });
    s.ok(
        "PUT",
        &format!("/providers/{pid}"),
        Some(json!({ "defaults": defaults })),
    )
    .await;
    assert_eq!(
        s.get(&format!("/providers/{pid}")).await["defaults"],
        defaults
    );
    // Sampling, cache lifetime and tier round-trip; unset ones are left out.
    let tuned = json!({ "reasoning_effort": "high", "temperature": null, "max_output_tokens": null,
                        "context_window": null, "timeout_secs": 60, "top_p": 0.5,
                        "prompt_cache_ttl": "1h", "service_tier": "flex" });
    s.ok(
        "PUT",
        &format!("/providers/{pid}"),
        Some(json!({ "defaults": tuned })),
    )
    .await;
    assert_eq!(s.get(&format!("/providers/{pid}")).await["defaults"], tuned);

    for bad in [
        json!({ "reasoning_effort": "high", "temperature": 3.0, "max_output_tokens": null, "context_window": null, "timeout_secs": 60 }),
        json!({ "reasoning_effort": "high", "temperature": null, "max_output_tokens": null, "context_window": null, "timeout_secs": 1 }),
        json!({ "reasoning_effort": "extreme", "temperature": null, "max_output_tokens": null, "context_window": null, "timeout_secs": 60 }),
        json!({ "reasoning_effort": "high", "temperature": null, "max_output_tokens": null, "context_window": null, "timeout_secs": 60, "top_p": 1.5 }),
        json!({ "reasoning_effort": "high", "temperature": null, "max_output_tokens": null, "context_window": null, "timeout_secs": 60, "prompt_cache_ttl": "2h" }),
        json!({ "reasoning_effort": "high", "temperature": null, "max_output_tokens": null, "context_window": null, "timeout_secs": 60, "service_tier": "turbo" }),
    ] {
        let r = s
            .send(
                "PUT",
                &format!("/providers/{pid}"),
                Some(json!({ "defaults": bad })),
            )
            .await;
        assert!(r.status().is_client_error(), "{bad}");
    }
    s.stop().await;
}

#[tokio::test]
async fn max_tokens_is_unset_unless_configured() {
    let s = server("prov-max-tokens").await;
    let pid = mock_id(&s).await;
    assert_eq!(
        s.get(&format!("/providers/{pid}")).await["defaults"]["max_output_tokens"],
        Value::Null
    );
    let unset = s.create(json!({ "provider_id": pid })).await;
    assert_eq!(params(&s, &unset).await["max_tokens"], Value::Null);

    // A value on the session itself is sent.
    let own = s
        .create(json!({ "provider_id": pid, "max_tokens": 777 }))
        .await;
    assert_eq!(params(&s, &own).await["max_tokens"], 777);

    // So is a provider default.
    s.ok(
        "PUT",
        &format!("/providers/{pid}"),
        Some(json!({ "defaults": { "reasoning_effort": "default", "temperature": null, "max_output_tokens": 2048,
                                   "context_window": null, "timeout_secs": 120 } })),
    )
    .await;
    let defaulted = s.create(json!({ "provider_id": pid })).await;
    assert_eq!(params(&s, &defaulted).await["max_tokens"], 2048);
    s.stop().await;
}

#[tokio::test]
async fn thinking_level_flows_from_provider_to_preset_to_session_and_changes_mid_chat() {
    let s = server("prov-thinking").await;
    let pid = mock_id(&s).await;
    s.ok(
        "PUT",
        &format!("/providers/{pid}"),
        Some(json!({ "defaults": { "reasoning_effort": "low", "temperature": 0.5, "max_output_tokens": 1234,
                                   "context_window": 50000, "timeout_secs": 120 } })),
    )
    .await;

    // Provider defaults apply to a plain session.
    let id = s.create(json!({ "provider_id": pid })).await;
    let d = s.get(&format!("/sessions/{id}")).await;
    assert_eq!(d["reasoning_effort"], "default");
    assert_eq!(d["effective_reasoning_effort"], "low");
    assert_eq!(d["settings"]["max_context_tokens"], 50000);
    let p = params(&s, &id).await;
    assert_eq!(p["thinking"], json!({ "enabled": true, "effort": "low" }));
    assert_eq!(p["max_tokens"], 1234);
    assert!((p["temperature"].as_f64().unwrap() - 0.5).abs() < 1e-6);

    // Changing it mid-conversation affects the next request, not the history.
    let history = s.get(&format!("/sessions/{id}")).await["raw"].clone();
    s.ok(
        "PATCH",
        &format!("/sessions/{id}"),
        Some(json!({ "reasoning_effort": "off" })),
    )
    .await;
    let d = s.get(&format!("/sessions/{id}")).await;
    assert_eq!(
        (
            d["reasoning_effort"].as_str(),
            d["effective_reasoning_effort"].as_str()
        ),
        (Some("off"), Some("off"))
    );
    assert_eq!(
        params(&s, &id).await["thinking"],
        json!({ "enabled": false })
    );
    let raw = s.get(&format!("/sessions/{id}")).await["raw"].clone();
    assert_eq!(
        raw.as_array().unwrap()[..history.as_array().unwrap().len()],
        history.as_array().unwrap()[..]
    );

    // Back to the provider's default.
    s.ok(
        "PATCH",
        &format!("/sessions/{id}"),
        Some(json!({ "reasoning_effort": "default" })),
    )
    .await;
    assert_eq!(
        params(&s, &id).await["thinking"],
        json!({ "enabled": true, "effort": "low" })
    );

    // Presets and explicit requests override the provider.
    let preset = s
        .ok(
            "POST",
            "/presets",
            Some(json!({ "name": "deep", "provider_id": pid, "reasoning_effort": "high" })),
        )
        .await;
    assert_eq!(preset["reasoning_effort"], "high");
    let id = s.create(json!({ "preset_id": preset["id"] })).await;
    assert_eq!(
        s.get(&format!("/sessions/{id}")).await["reasoning_effort"],
        "high"
    );
    assert_eq!(
        params(&s, &id).await["thinking"],
        json!({ "enabled": true, "effort": "high" })
    );
    let id = s
        .create(json!({ "preset_id": preset["id"], "reasoning_effort": "medium" }))
        .await;
    assert_eq!(
        s.get(&format!("/sessions/{id}")).await["reasoning_effort"],
        "medium"
    );
    s.stop().await;
}

#[tokio::test]
async fn model_lists_come_from_the_provider_or_explain_why_not() {
    let s = server("prov-models").await;
    let pid = mock_id(&s).await;
    let m = s
        .ok("POST", &format!("/providers/{pid}/models"), None)
        .await;
    assert_eq!(m["models"], json!(["mock"]));
    let m = s
        .ok("POST", "/providers/models", Some(json!({ "kind": "mock" })))
        .await;
    assert_eq!(m["models"], json!(["mock"]));

    // An unreachable server is a gateway error with a message (the UI falls back to typing).
    let r = s
        .send(
            "POST",
            "/providers/models",
            Some(json!({ "kind": "openai_compatible", "base_url": "http://127.0.0.1:9/v1",
                         "defaults": { "reasoning_effort": "default", "temperature": null, "max_output_tokens": null,
                                       "context_window": null, "timeout_secs": 5 } })),
        )
        .await;
    assert_eq!(r.status(), 502);
    assert!(r.text().await.unwrap().contains("list models"));
    // Missing pieces are reported as such.
    let r = s
        .send(
            "POST",
            "/providers/models",
            Some(json!({ "kind": "openai_compatible" })),
        )
        .await;
    assert_eq!(r.status(), 400);
    s.stop().await;
}

#[tokio::test]
async fn the_model_can_be_switched_mid_chat_without_touching_history() {
    let s = server("prov-model-switch").await;
    let pid = mock_id(&s).await;
    let id = s
        .create(json!({ "provider_id": pid, "model": "mock" }))
        .await;
    assert_eq!(params(&s, &id).await["model"], "mock");
    let history = s.get(&format!("/sessions/{id}")).await["raw"].clone();

    s.ok(
        "PATCH",
        &format!("/sessions/{id}"),
        Some(json!({ "model": "  mock-large  " })),
    )
    .await;
    let d = s.get(&format!("/sessions/{id}")).await;
    assert_eq!(d["model"], "mock-large");
    assert_eq!(d["settings"]["model"], "mock-large");
    assert_eq!(params(&s, &id).await["model"], "mock-large");
    let raw = s.get(&format!("/sessions/{id}")).await["raw"].clone();
    assert_eq!(
        raw.as_array().unwrap()[..history.as_array().unwrap().len()],
        history.as_array().unwrap()[..]
    );

    // The list shows it, and it survives a restart of the loop (stored, not only live).
    let list = s.get("/sessions").await;
    assert_eq!(
        list.as_array()
            .unwrap()
            .iter()
            .find(|x| x["id"] == id.as_str())
            .unwrap()["model"],
        "mock-large"
    );
    s.ok("POST", &format!("/sessions/{id}/cancel"), None).await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(params(&s, &id).await["model"], "mock-large");

    for bad in [json!(""), json!("   "), json!("a\nb")] {
        let r = s
            .send(
                "PATCH",
                &format!("/sessions/{id}"),
                Some(json!({ "model": bad })),
            )
            .await;
        assert_eq!(r.status(), 400, "{bad}");
    }
    s.stop().await;
}

/// A stand-in for OpenRouter's public listings; counts the calls so the cache can be seen.
async fn fake_openrouter() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
    use axum::routing::get;
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = calls.clone();
    let app = axum::Router::new()
        .route(
            "/api/v1/providers",
            get(move || {
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async {
                    axum::Json(json!({ "data": [
                        { "slug": "together", "name": "Together" },
                        { "slug": "deepinfra", "name": "DeepInfra" },
                    ]}))
                }
            }),
        )
        .route(
            "/api/v1/models/meta-llama/llama-x/endpoints",
            get(|| async {
                axum::Json(json!({ "data": { "endpoints": [
                    { "provider_name": "DeepInfra", "tag": "deepinfra/fp8", "quantization": "fp8" },
                ]}}))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/api/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, calls)
}

#[tokio::test]
async fn openrouter_routing_candidates_are_listed_and_cached() {
    let s = server("or-candidates").await;
    let (base, calls) = fake_openrouter().await;
    let form = json!({ "kind": "openai_compatible", "vendor": "openrouter", "base_url": base,
                       "default_model": "meta-llama/llama-x" });
    let got = s
        .ok(
            "POST",
            "/providers/openrouter/providers?model=meta-llama/llama-x",
            Some(form.clone()),
        )
        .await;
    assert_eq!(
        got["providers"][0],
        json!({ "slug": "deepinfra", "name": "DeepInfra" })
    );
    assert_eq!(got["providers"].as_array().unwrap().len(), 2);
    assert_eq!(got["endpoints"][0]["tag"], "deepinfra/fp8");
    // An unknown model only drops the hints; the list is cached.
    let again = s
        .ok(
            "POST",
            "/providers/openrouter/providers?model=nobody/none",
            Some(form),
        )
        .await;
    assert_eq!(again["endpoints"], json!([]));
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    // Another vendor's host is never asked.
    let other = s
        .send(
            "POST",
            "/providers/openrouter/providers",
            Some(json!({ "kind": "openai_compatible", "vendor": "custom", "base_url": "http://127.0.0.1:9/v1" })),
        )
        .await;
    assert_eq!(other.status(), 400);
    s.stop().await;
}

#[tokio::test]
async fn web_search_is_offered_once_and_its_key_stays_masked() {
    let s = server("web-search").await;
    let tools = |id: String| {
        let s = &s;
        async move {
            s.get(&format!("/sessions/{id}")).await["tools"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|t| t["name"].as_str().map(str::to_string))
                .collect::<Vec<_>>()
        }
    };
    let create = |extra: Value| {
        let mut body = json!({ "provider_id": "mock", "builtin_tools": false, "builtin_groups": ["utilities"] });
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        s.create(body)
    };
    // Every model gets it, unless the provider searches by itself.
    let plain = create(json!({})).await;
    assert!(tools(plain).await.iter().any(|t| t == "web_search"));
    let native =
        create(json!({ "enabled_server_tools": { "web_search": { "enabled": true } } })).await;
    assert!(!tools(native).await.iter().any(|t| t == "web_search"));

    // The key is masked, kept when sent back masked, and the setting can turn search off.
    let saved = s
        .ok(
            "PUT",
            "/settings/web-search",
            Some(json!({ "provider": "tavily", "api_key": "tvly-0123456789abcdef" })),
        )
        .await;
    let masked = saved["api_key"].as_str().unwrap().to_string();
    assert_ne!(masked, "tvly-0123456789abcdef");
    assert_eq!(saved["api_key_source"], "inline");
    let again = s
        .ok(
            "PUT",
            "/settings/web-search",
            Some(json!({ "provider": "disabled", "api_key": masked })),
        )
        .await;
    assert_eq!(again["api_key"], saved["api_key"]);
    let off = create(json!({})).await;
    assert!(!tools(off).await.iter().any(|t| t == "web_search"));
    let bad = s
        .send(
            "PUT",
            "/settings/web-search",
            Some(json!({ "provider": "bing" })),
        )
        .await;
    assert_eq!(bad.status(), 400);
    let test = s.ok("POST", "/settings/web-search/test", None).await;
    assert_eq!(test["ok"], false);
    assert!(test["error"].as_str().unwrap().contains("turned off"));
    s.stop().await;
}

/// A vendor only the models.dev catalog knows keeps its id and gets its endpoint once.
#[tokio::test]
async fn a_catalog_vendor_is_saved_with_its_endpoint_and_keeps_its_id() {
    let s = server("prov-catalog").await;
    let list = s.get("/catalog/vendors").await;
    // Tests never go online.
    assert_eq!(list["online"], false);
    assert_eq!(list["checked_at"], Value::Null);
    let vendors = list["vendors"].as_array().unwrap();
    let vendor = |id: &str| vendors.iter().find(|v| v["id"] == id);
    assert!(vendor("anthropic").is_none(), "built in");
    let groq = vendor("groq").unwrap();
    assert_eq!(groq["kinds"][0], "openai_compatible");
    assert_eq!(groq["env"], "GROQ_API_KEY");

    let body = json!({ "name": "G", "kind": "openai_compatible", "vendor": "groq",
                       "api_key": "k", "default_model": "m" });
    let made = s.ok("POST", "/providers", Some(body)).await;
    assert_eq!(made["vendor"], "groq");
    assert_eq!(made["base_url"], groq["base_url"]);
    let path = format!("/providers/{}", made["id"].as_str().unwrap());
    let edit = json!({ "name": "G2", "base_url": "https://proxy.example/v1" });
    s.ok("PUT", &path, Some(edit)).await;
    let saved = s.get(&path).await;
    assert_eq!(
        (&saved["vendor"], &saved["base_url"]),
        (&json!("groq"), &json!("https://proxy.example/v1"))
    );

    let bad = json!({ "name": "X", "kind": "openai_compatible", "vendor": "no-such-vendor",
                      "base_url": "https://x.example/v1", "default_model": "m" });
    assert_eq!(s.send("POST", "/providers", Some(bad)).await.status(), 400);

    let models = s.get("/catalog/models?vendor=gemini").await;
    let models = models.as_array().unwrap();
    assert!(
        models
            .iter()
            .any(|m| m["context_window"].as_u64() > Some(200_000))
    );
    assert_eq!(
        s.send("GET", "/catalog/vendors/groq/logo", None)
            .await
            .status(),
        404
    );
    assert_eq!(s.send("POST", "/catalog/refresh", None).await.status(), 502);
}

/// The thinking levels of a model, before and after its provider is saved.
#[tokio::test]
async fn a_model_says_which_thinking_levels_it_takes() {
    let s = server("prov-model-info").await;
    let form = json!({ "kind": "anthropic", "vendor": "anthropic" });
    let path = "/providers/model-info?model=claude-opus-4-6";
    let info = s.ok("POST", path, Some(form)).await;
    let thinking = &info["thinking"];
    assert_eq!(
        thinking["options"],
        json!(["off", "low", "medium", "high", "max"])
    );
    assert_eq!(thinking["sent"]["xhigh"], "high");
    assert_eq!(thinking["sent"]["minimal"], "low");
    assert!(info["context_window"].as_u64() >= Some(200_000));

    let body = json!({ "name": "Z", "kind": "openai_compatible", "vendor": "zai",
                       "base_url": "https://api.z.ai/api/paas/v4", "api_key": "k",
                       "default_model": "glm-5",
                       "defaults": { "reasoning_effort": "minimal", "temperature": null,
                                     "max_output_tokens": null, "context_window": null,
                                     "timeout_secs": 60 } });
    let made = s.ok("POST", "/providers", Some(body)).await;
    assert_eq!(made["defaults"]["reasoning_effort"], "minimal");
    let id = made["id"].as_str().unwrap();
    let info = s
        .get(&format!("/providers/{id}/model-info?model=glm-5"))
        .await;
    assert_eq!(info["thinking"]["options"], json!(["off", "medium"]));
    assert_eq!(info["thinking"]["switch"], true);
    // The offline model takes anything.
    let mock = mock_id(&s).await;
    let info = s
        .get(&format!("/providers/{mock}/model-info?model=mock"))
        .await;
    assert_eq!(info["thinking"]["sent"]["max"], "max");
}

/// A provider that refuses the thinking level `max` and answers everything else.
async fn fake_without_max() -> String {
    use axum::http::{StatusCode, header};
    use axum::response::IntoResponse;
    use axum::routing::post;
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        post(|axum::Json(body): axum::Json<Value>| async move {
            if body["reasoning_effort"] == "max" {
                let error = json!({ "error": { "param": "reasoning_effort",
                    "message": "Invalid value for 'reasoning_effort': 'max'" } });
                return (StatusCode::BAD_REQUEST, axum::Json(error)).into_response();
            }
            let chunk = json!({ "choices": [{ "index": 0, "delta": { "content": "Fine." },
                                              "finish_reason": "stop" }] });
            let sse = format!("data: {chunk}\n\ndata: [DONE]\n\n");
            ([(header::CONTENT_TYPE, "text/event-stream")], sse).into_response()
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

/// A refused thinking level is a stored notice, wherever the chat goes on.
#[tokio::test]
async fn a_refused_thinking_level_stays_in_the_chat() {
    let s = server("prov-refused-level").await;
    let body = json!({ "name": "Picky", "kind": "openai_compatible",
                       "base_url": fake_without_max().await, "api_key": "k",
                       "default_model": "picky-1",
                       "defaults": { "reasoning_effort": "max", "temperature": null,
                                     "max_output_tokens": null, "context_window": null,
                                     "timeout_secs": 60 } });
    let pid = s.ok("POST", "/providers", Some(body)).await["id"].clone();
    let id = s
        .create(json!({ "provider_id": pid, "model": "picky-1", "title": "Levels" }))
        .await;
    let sse = reqwest::get(format!("{}/sessions/{id}/events", s.base))
        .await
        .unwrap();
    let answered = |n: usize| move |d: &Value| status(d) == "idle" && raw_len(d) == n;
    s.steer(&id, "one").await;
    s.wait_for(&id, answered(2)).await;
    // What was refused is remembered: the second turn has nothing to say.
    s.steer(&id, "two").await;
    let d = s.wait_for(&id, answered(4)).await;

    let notices = d["notices"].as_array().unwrap();
    assert_eq!(notices.len(), 1, "{d}");
    let n = &notices[0];
    assert_eq!(n["kind"], "thinking_adjusted");
    assert_eq!(
        (&n["level"], &n["after_seq"]),
        (&json!("warning"), &json!(0))
    );
    assert_eq!(n["meta"]["asked"], "max");
    assert_ne!(n["meta"]["sent"], "max");
    assert!(n["message"].as_str().unwrap().contains("`max`"), "{n}");

    let events = read_sse(sse, |evs| {
        evs.iter().any(|e| e["event"]["event"] == "completed")
    })
    .await;
    let told: Vec<&Value> = events
        .iter()
        .filter(|e| e["event"]["event"] == "notice")
        .map(|e| &e["event"])
        .collect();
    assert_eq!(told.len(), 1, "{events:?}");
    for key in ["id", "after_seq", "kind", "meta"] {
        assert_eq!(told[0][key], n[key]);
    }

    // Branches keep what belongs to the messages they share.
    let kept = async |path: &str, body: Value| {
        let d = s
            .ok("POST", &format!("/sessions/{id}/{path}"), Some(body))
            .await;
        d["notices"].as_array().unwrap().len()
    };
    assert_eq!(kept("fork", json!({ "up_to_seq": 2 })).await, 1);
    assert_eq!(kept("messages/2/edit", json!({ "content": "2" })).await, 1);
    assert_eq!(kept("messages/3/regenerate", json!({})).await, 1);
    assert_eq!(kept("messages/1/regenerate", json!({})).await, 0);

    // So does a private chat, in its own database.
    let private = s
        .create(json!({ "provider_id": pid, "model": "picky-2", "ephemeral": true }))
        .await;
    s.steer(&private, "one").await;
    let d = s.wait_for(&private, answered(2)).await;
    assert_eq!(d["notices"].as_array().unwrap().len(), 1, "{d}");
    s.stop().await;
}
