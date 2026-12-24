use super::overlay::{BUILTIN_VENDORS, EXTRA_PROVIDERS, Protocol, provider_id};
use super::*;

fn catalog(providers: &str) -> Catalog {
    let model = r#""models": {"m": {"id": "m"}}"#;
    let makers = ["anthropic", "google", "openai"]
        .map(|id| format!(r#""{id}": {{"id": "{id}", "name": "{id}", {model}}}"#))
        .join(",");
    Catalog::parse(format!("{{{makers}{providers}}}").as_bytes()).unwrap()
}

#[test]
fn the_snapshot_is_usable() {
    let c = Catalog::bundled().unwrap();
    assert!(c.providers().count() > 100);
    let priced = c
        .providers()
        .flat_map(|p| p.models.values())
        .filter(|m| m.cost.is_some())
        .count();
    assert!(priced > 1000, "{priced}");

    let vendors = c.vendors();
    assert!(vendors.len() > 50, "{}", vendors.len());
    let mut ids: Vec<_> = vendors.iter().map(|v| v.provider.id.as_str()).collect();
    ids.sort_unstable();
    let all = ids.len();
    ids.dedup();
    assert_eq!(ids.len(), all, "duplicate vendors");
    for v in &vendors {
        assert!(
            !v.protocols.is_empty() && v.base_url.contains("://"),
            "{v:?}"
        );
        assert!(!BUILTIN_VENDORS.contains(&v.provider.id.as_str()));
    }
    for id in ["groq", "togetherai", "mistral", "cerebras", "deepinfra"] {
        assert!(ids.contains(&id), "{id}");
    }
}

/// Fails when a new snapshot renames or drops a provider the overlay points to.
#[test]
fn every_overlay_id_exists() {
    let c = Catalog::bundled().unwrap();
    let urls = [
        None,
        Some("https://open.bigmodel.cn/api/paas/v4"),
        Some("https://open.bigmodel.cn/api/coding/paas/v4"),
        Some("https://api.z.ai/api/coding/paas/v4"),
        Some("https://api.moonshot.cn/v1"),
        Some("https://api.kimi.com/coding"),
        Some("https://api.kimi.ai/coding"),
        Some("https://api.minimaxi.com/v1"),
        Some("https://dashscope-intl.aliyuncs.com/compatible-mode/v1"),
        Some("https://ollama.com/v1"),
    ];
    for vendor in BUILTIN_VENDORS {
        for url in urls {
            if let Some(id) = provider_id(vendor, url) {
                assert!(
                    c.provider(id).is_some(),
                    "models.dev has no `{id}` (for `{vendor}`): update overlay::provider_id"
                );
                assert!(
                    !c.vendors().iter().any(|v| v.provider.id == id),
                    "`{id}` is offered twice: add it to overlay::COVERED"
                );
            }
        }
    }
}

/// Fails when models.dev starts to list a provider that Oort only had because it did not.
#[test]
fn extra_providers_are_still_missing_upstream() {
    let plain = |id: &str| id.replace(['-', '_'], "").to_ascii_lowercase();
    let c = Catalog::bundled().unwrap();
    for extra in EXTRA_PROVIDERS {
        assert!(BUILTIN_VENDORS.contains(&extra));
        assert_eq!(provider_id(extra, None), None);
        if let Some(p) = c.providers().find(|p| plain(&p.id) == plain(extra)) {
            panic!(
                "models.dev now has `{}`: map `{extra}` to it in overlay::provider_id and drop it \
                 from EXTRA_PROVIDERS",
                p.id
            );
        }
    }
}

#[test]
fn a_provider_that_appears_upstream_is_not_offered_twice() {
    let c = catalog(
        r#", "Ollama": {"id": "Ollama", "name": "Ollama", "npm": "@ai-sdk/openai-compatible", "api": "http://127.0.0.1:11434/v1"},
        "open-code-go": {"id": "open-code-go", "name": "Go", "npm": "@ai-sdk/openai-compatible", "api": "https://x.example/v1"}"#,
    );
    assert_eq!(c.vendors(), []);
}

#[test]
fn only_providers_that_oort_can_talk_to_are_offered() {
    let entry = |id: &str, npm: &str, api: &str| {
        format!(r#", "{id}": {{"id": "{id}", "name": "{id}", "npm": "{npm}", "api": {api}}}"#)
    };
    let c = catalog(
        &[
            entry(
                "chat",
                "@ai-sdk/openai-compatible",
                r#""https://a.example/v1""#,
            ),
            entry("both", "@ai-sdk/openai", r#""https://b.example/v1""#),
            entry("claude", "@ai-sdk/anthropic", r#""https://c.example/v1""#),
            entry(
                "local",
                "@ai-sdk/openai-compatible",
                r#""http://127.0.0.1:1234/v1""#,
            ),
            entry("no-url", "@ai-sdk/openai-compatible", "null"),
            entry(
                "plain",
                "@ai-sdk/openai-compatible",
                r#""http://d.example/v1""#,
            ),
            entry(
                "tricky",
                "@ai-sdk/openai-compatible",
                r#""http://127.0.0.1@e.example/v1""#,
            ),
            entry(
                "template",
                "@ai-sdk/openai-compatible",
                r#""https://${HOST}/v1""#,
            ),
            entry(
                "bedrock",
                "@ai-sdk/amazon-bedrock",
                r#""https://f.example/v1""#,
            ),
            entry("groq", "@ai-sdk/groq", "null"),
        ]
        .concat(),
    );
    let got: Vec<_> = c
        .vendors()
        .iter()
        .map(|v| (v.provider.id.clone(), v.protocols[0]))
        .collect();
    assert_eq!(
        got,
        [
            ("both".to_string(), Protocol::OpenaiResponses),
            ("chat".to_string(), Protocol::OpenaiChat),
            ("claude".to_string(), Protocol::Anthropic),
            ("groq".to_string(), Protocol::OpenaiChat),
            ("local".to_string(), Protocol::OpenaiChat),
        ]
    );
}

#[test]
fn an_odd_entry_does_not_cost_the_others() {
    let c = catalog(r#", "odd": {"id": 3}, "fine": {"id": "fine", "name": "Fine"}"#);
    assert!(c.provider("odd").is_none() && c.provider("fine").is_some());
    assert!(matches!(
        Catalog::parse(b"{}"),
        Err(CatalogError::Incomplete(_))
    ));
    assert!(Catalog::parse(b"<html>").is_err());
}

#[test]
fn regions_and_plans_are_told_apart_by_endpoint() {
    for (vendor, url, id) in [
        ("zai", None, Some("zai")),
        (
            "zai",
            Some("https://open.bigmodel.cn/api/v1"),
            Some("zhipuai"),
        ),
        (
            "zai",
            Some("https://api.z.ai/api/coding/paas/v4"),
            Some("zai-coding-plan"),
        ),
        // Not a subdomain.
        ("zai", Some("https://notbigmodel.cn/v1"), Some("zai")),
        (
            "kimi",
            Some("https://api.moonshot.cn/v1"),
            Some("moonshotai-cn"),
        ),
        (
            "minimax",
            Some("https://api.minimaxi.com/v1"),
            Some("minimax-cn"),
        ),
        ("qwen", None, Some("alibaba-cn")),
        ("gemini", Some("https://proxy.example/v1"), Some("google")),
        ("togetherai", None, Some("togetherai")),
        ("ollama", None, None),
        ("custom", Some("https://api.groq.com/openai/v1"), None),
    ] {
        assert_eq!(provider_id(vendor, url), id, "{vendor} {url:?}");
    }
}

#[test]
fn models_are_found_under_the_names_they_go_by() {
    let c = Catalog::bundled().unwrap();
    let id = |provider, model: &str| c.model(provider, model).map(|m| m.id.as_str());
    assert_eq!(id("google", "models/gemini-4-neon"), Some("gemini-4-neon"));
    assert_eq!(id("minimax", "minimax-m3"), Some("MiniMax-M3"));
    assert_eq!(
        id("anthropic", "claude-opus-5-6[1m]"),
        Some("claude-opus-5-6")
    );
    // A dated name, but not another version.
    assert_eq!(
        id("anthropic", "claude-opus-5-20260601"),
        Some("claude-opus-5")
    );
    assert_eq!(id("anthropic", "claude-opus-5-99"), None);
    assert_eq!(id("openai", "gpt-5.99"), None);
    assert_eq!(id("openai", "my-finetune"), None);
}

#[test]
fn prices() {
    let c = Catalog::bundled().unwrap();
    let input = |provider, model| c.cost(provider, model).map(|p| p.input);
    assert_eq!(input("anthropic", "claude-opus-5-6"), Some(4.0));
    // No longer listed by the maker.
    assert_eq!(input("anthropic", "claude-sonnet-4-5-20250929"), Some(3.0));
    assert_eq!(input("openai", "gpt-5-mini-2025-08-07"), Some(0.25));
    assert_eq!(input("openai", "gpt-5.99"), None);
    // Regions have their own.
    assert_ne!(input("zai", "glm-5.3"), input("zhipuai", "glm-5.3"));
}

#[test]
fn thinking_levels() {
    use Level::*;
    let c = Catalog::bundled().unwrap();
    let levels = |provider, model| c.thinking(provider, model).map(|t| t.levels);
    assert_eq!(
        levels(Some("google"), "gemini-4-neon"),
        Some(vec![Low, Medium, High, XHigh])
    );
    assert_eq!(
        levels(Some("anthropic"), "claude-opus-4-6"),
        Some(vec![Low, Medium, High, Max])
    );
    // Through a proxy, and as Bedrock names it.
    assert_eq!(
        levels(None, "anthropic/claude-opus-4.6"),
        Some(vec![Low, Medium, High, Max])
    );
    assert_eq!(
        levels(None, "us.anthropic.claude-opus-4-6-v1:0"),
        Some(vec![Low, Medium, High, Max])
    );
    assert_eq!(levels(None, "my-model"), None);
    // Only a switch: whether the server behind another name has it is unknown.
    assert!(c.thinking(Some("zai"), "glm-5").unwrap().toggle);
    assert_eq!(c.thinking(None, "glm-5"), None);
    // Does not think.
    assert_eq!(
        c.thinking(Some("openai"), "gpt-4o"),
        Some(ThinkingSupport::default())
    );
}
