use super::*;

#[test]
fn provider_views_mask_and_updates_keep_secrets() {
    let rec = ProviderInput {
        name: Some("g".into()),
        kind: Some(ProviderKind::Gemini),
        api_key: Some("AIzaSyD-0123456789-9x2Q".into()),
        extra_headers: Some(BTreeMap::from([
            ("x-api-key".into(), "supersecretvalue1234".into()),
            ("x-org".into(), "acme".into()),
        ])),
        ..Default::default()
    }
    .create()
    .unwrap();
    let view = ProviderView::from(&rec);
    assert_eq!(view.api_key.as_deref(), Some("AIza…9x2Q"));
    assert_eq!(view.api_key_source, SecretSource::Inline);
    assert_eq!(view.extra_headers["x-api-key"], "supe…1234");
    assert_eq!(view.extra_headers["x-org"], "acme");
    let json = serde_json::to_string(&view).unwrap();
    assert!(!json.contains("0123456789") && !json.contains("supersecret"));

    // Echo the view back (what a form does) with one change: secrets survive.
    let updated = ProviderInput {
        api_key: view.api_key.clone(),
        extra_headers: Some(view.extra_headers.clone()),
        default_model: Some("gemini-2.5-flash".into()),
        ..Default::default()
    }
    .apply(&rec)
    .unwrap();
    assert_eq!(updated.api_key, rec.api_key);
    assert_eq!(updated.extra_headers, rec.extra_headers);
    assert_eq!(updated.default_model, "gemini-2.5-flash");
    assert!(updated.updated_at > rec.updated_at);

    // Empty keeps, env reference replaces and is shown unmasked.
    let kept = ProviderInput {
        api_key: Some(String::new()),
        ..Default::default()
    }
    .apply(&rec)
    .unwrap();
    assert_eq!(kept.api_key, rec.api_key);
    let env = ProviderInput {
        api_key: Some("env:GEMINI_API_KEY".into()),
        ..Default::default()
    }
    .apply(&rec)
    .unwrap();
    let v = ProviderView::from(&env);
    assert_eq!(v.api_key.as_deref(), Some("env:GEMINI_API_KEY"));
    assert_eq!(v.api_key_source, SecretSource::Env);

    let err = ProviderInput {
        kind: Some(ProviderKind::Openai),
        ..Default::default()
    }
    .apply(&rec)
    .unwrap_err();
    assert!(err.to_string().contains("kind"));
}

#[test]
fn mcp_validation_and_token_merge() {
    let rec = McpServerInput {
        name: Some("remote".into()),
        transport: Some(McpTransportKind::StreamableHttp),
        url: Some("http://localhost:9/mcp".into()),
        auth: Some(AuthInput::Bearer {
            token: Some("tok-0123456789abcdef".into()),
        }),
        ..Default::default()
    }
    .create()
    .unwrap();
    let McpServerView { auth, .. } = McpServerView::from(&rec);
    let AuthView::Bearer { token, .. } = auth else {
        panic!()
    };
    assert_eq!(token, "tok-…cdef");
    let kept = McpServerInput {
        auth: Some(AuthInput::Bearer { token: Some(token) }),
        ..Default::default()
    }
    .apply(&rec)
    .unwrap();
    assert_eq!(kept.auth, rec.auth);

    for bad in [
        McpServerInput {
            name: Some("bad name".into()),
            transport: Some(McpTransportKind::Stdio),
            command: Some("x".into()),
            ..Default::default()
        },
        McpServerInput {
            name: Some("a__b".into()),
            transport: Some(McpTransportKind::Stdio),
            command: Some("x".into()),
            ..Default::default()
        },
        McpServerInput {
            name: Some("nocmd".into()),
            transport: Some(McpTransportKind::Stdio),
            ..Default::default()
        },
    ] {
        assert!(bad.create().is_err());
    }
}
