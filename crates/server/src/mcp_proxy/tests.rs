use super::*;

#[test]
fn omitted_arguments_are_empty_and_wrong_types_are_named() {
    for empty in [None, Some(json!(null)), Some(json!("")), Some(json!("  "))] {
        assert_eq!(target_arguments(empty.as_ref()), Ok(json!({})));
    }
    for (value, kind) in [
        (json!([1]), "array"),
        (json!("{}"), "string"),
        (json!(1), "number"),
        (json!(true), "boolean"),
    ] {
        let error = target_arguments(Some(&value)).unwrap_err();
        assert!(error.ends_with(&format!("got: {kind}")), "{error}");
    }
}

#[test]
fn identifiers_split_into_words() {
    assert_eq!(
        words("createPullRequest list_issues, v2-API"),
        ["create", "pull", "request", "list", "issues", "v2", "api"]
    );
}

#[test]
fn the_section_is_sorted_and_summarizes_tool_names() {
    let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let section = prompt_section(vec![
        ("jira".into(), names(&["get_sprint"])),
        (
            "github".into(),
            names(&["list_issues", "create_issue", "get_pull_request"]),
        ),
    ])
    .unwrap();
    assert!(
        section
            .contains("- `github` (3 tools) — issue, pull, request\n- `jira` (1 tools) — sprint")
    );
    assert_eq!(
        section_of(&format!("be brief\n\n{section}")),
        Some(&*section)
    );
    assert!(prompt_section(vec![]).is_none());
    assert!(section_of("be brief").is_none());
}

#[tokio::test]
async fn search_without_query_lists_servers_and_server_tools() {
    use oort_agent::{LocalTool, LocalToolExecutor};
    use oort_storage::SqliteSessionStore;

    struct Dummy(&'static str);
    impl Tool for Dummy {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition::new(self.0, "desc", json!({ "type": "object" }))
        }
    }
    #[async_trait]
    impl LocalTool for Dummy {
        async fn run(&self, _: Value, _: ToolContext) -> Result<ToolOutput, ToolError> {
            Ok(ToolOutput::ok("ok"))
        }
    }

    let store: Arc<dyn ConfigStore> = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let ex: Arc<dyn ToolExecutor> = Arc::new(
        LocalToolExecutor::new()
            .with_tool(Arc::new(Dummy("navigate_page")))
            .with_tool(Arc::new(Dummy("take_screenshot"))),
    );
    let browser = FoldedServer::with("browser", "s1", None, Some(Loaded::of(ex)));
    let idle = FoldedServer::unavailable("github", "s2");
    let proxy = McpProxy::new(vec![browser, idle], None, store);

    // 1. Empty args -> lists servers without starting them.
    let listed: Value = serde_json::from_str(&proxy.search(&json!({})).await.unwrap()).unwrap();
    assert_eq!(
        listed["servers"],
        json!([
            { "name": "browser", "mode": "on_demand" },
            { "name": "github", "mode": "on_demand" },
        ])
    );

    // 2. `server` without `query` -> lists that server's tools with offset pagination.
    let page1: Value = serde_json::from_str(
        &proxy
            .search(&json!({ "server": "browser", "limit": 1, "offset": 0 }))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(page1["server"], "browser");
    assert_eq!(page1["total_tools"], 2);
    assert_eq!(page1["has_more"], true);
    assert_eq!(page1["next_offset"], 1);
    assert_eq!(page1["tools"].as_array().unwrap().len(), 1);

    let page2: Value = serde_json::from_str(
        &proxy
            .search(&json!({ "server": "browser", "limit": 1, "offset": 1 }))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(page2["has_more"], false);
    assert_eq!(page2["tools"].as_array().unwrap().len(), 1);
}
