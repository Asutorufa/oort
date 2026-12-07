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
