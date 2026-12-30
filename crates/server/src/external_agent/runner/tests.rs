use std::path::PathBuf;

use super::*;
use crate::session_tools::RENDER_WIDGET;

#[test]
fn empty_elicitation_content_is_left_out() {
    use oort_agent::ApprovalDecision;
    let call = ToolCall::new("c1", "ask_user", serde_json::json!({}));
    let answer = |content: &str| {
        let (action, _, declined) = super::elicitation_answer(
            &ApprovalDecision::Answer {
                content: content.into(),
            },
            &call,
        );
        assert!(!declined);
        serde_json::to_value(action).unwrap()
    };
    let empty = answer(r#"{"action":"accept","content":{}}"#);
    assert!(empty.get("content").is_none_or(|c| c.is_null()), "{empty}");
    let filled = answer(r#"{"action":"accept","content":{"color":"red"}}"#);
    assert_eq!(filled["content"]["color"], "red", "{filled}");
}

#[test]
fn secret_elicitation_fields_are_masked_in_the_chat() {
    use oort_agent::ApprovalDecision;
    let call = ToolCall::new(
        "c1",
        "ask_user",
        serde_json::json!({
            "elicitation": { "mode": "form", "schema": { "properties": {
                "db": { "type": "string" },
                "token": { "type": "string", "format": "password" }
            } } }
        }),
    );
    let (action, shown, declined) = super::elicitation_answer(
        &ApprovalDecision::Answer {
            content: r#"{"action":"accept","content":{"db":"SQLite","token":"s3cr3t"}}"#.into(),
        },
        &call,
    );
    assert!(!declined);
    assert!(shown.contains("db: SQLite"), "{shown}");
    assert!(!shown.contains("s3cr3t"), "{shown}");
    // The agent still gets the real value.
    let action = serde_json::to_value(action).unwrap();
    assert_eq!(action["content"]["token"], "s3cr3t", "{action}");
}

#[test]
fn finds_local_image_targets() {
    let text = "![a](/home/me/x.png) and [saved](file:///tmp/y%20z.JPG \"t\") \
                    ![b](</p a/c.webp>) [w](https://e.com/x.png) ![d](/api/attachments/1) \
                    [doc](/home/me/n.txt) ![e](/w/run(1)/e.gif) \
                    ![j](file:///home/me/%E7%94%BB%E5%83%8F%20%E6%83%91%E6%98%9F.png) \
                    ![l](file://localhost/srv/%E6%96%87%E4%BB%B6.gif) ![日本](/home/me/青い惑星.jpg)";
    let found: Vec<_> = super::local_image_targets(text)
        .into_iter()
        .map(|(r, p)| (text[r].to_string(), p))
        .collect();
    assert_eq!(
        found,
        [
            ("/home/me/x.png".to_string(), "/home/me/x.png".to_string()),
            ("file:///tmp/y%20z.JPG".into(), "/tmp/y z.JPG".into()),
            ("</p a/c.webp>".into(), "/p a/c.webp".into()),
            ("/w/run(1)/e.gif".into(), "/w/run(1)/e.gif".into()),
            (
                "file:///home/me/%E7%94%BB%E5%83%8F%20%E6%83%91%E6%98%9F.png".into(),
                "/home/me/画像 惑星.png".into(),
            ),
            (
                "file://localhost/srv/%E6%96%87%E4%BB%B6.gif".into(),
                "/srv/文件.gif".into(),
            ),
            (
                "/home/me/青い惑星.jpg".into(),
                "/home/me/青い惑星.jpg".into()
            ),
        ]
    );
}

#[test]
fn auto_choices_follow_both_policies() {
    use ApprovalPolicyKind::*;
    use PermissionPolicy::*;
    use oort_storage::acp::PermissionPolicy;
    assert_eq!(auto_choice(Ask, AlwaysAsk, Some("read")), None);
    assert_eq!(auto_choice(Delegate, AlwaysAsk, Some("execute")), None);
    assert_eq!(
        auto_choice(Delegate, AutoReadonly, Some("execute")),
        Some(ExternalPermissionChoice::AllowOnce)
    );
    assert_eq!(
        auto_choice(Ask, AutoReadonly, Some("read")),
        Some(ExternalPermissionChoice::AllowOnce)
    );
    assert_eq!(auto_choice(Ask, AutoReadonly, Some("edit")), None);
    assert_eq!(
        auto_choice(Ask, AutoAll, Some("delete")),
        Some(ExternalPermissionChoice::AllowOnce)
    );
}

#[test]
fn oort_display_tools_need_no_permission() {
    let named = |title: &str| {
        let mut c = ExternalToolCall::new("1", title);
        c.raw_input = Some(json!({"widget_type": "markdown"}));
        call_name(&c)
    };
    assert!(is_display_only(&named("Run mcp_oort_render_widget")));
    assert!(is_display_only(&named("mcp__oort__render_canvas")));
    assert!(is_display_only(&named("mcp__oort__search_stickers")));
    assert!(is_display_only(&named("mcp__oort__channel_react")));
    assert!(is_display_only(&named("mcp__oort__list_library_notebooks")));
    assert!(is_display_only(&named("mcp__oort__search_library")));
    assert!(is_display_only(&named("mcp__oort__read_library_item")));
    assert!(!is_display_only(&named("mcp__oort__save_library_item")));
    assert!(!is_display_only(&named("mcp__oort__memory_save")));
    assert!(!is_display_only(&named("mcp__other__render_widget")));
    assert!(!is_display_only(&named("mcp__other__search_stickers")));
}

#[test]
fn widget_calls_keep_oort_names() {
    let mut c = ExternalToolCall::new("1", "mcp__oort__render_widget");
    c.raw_input = Some(json!({"type": "markdown"}));
    assert_eq!(call_name(&c), RENDER_WIDGET);
    let mut lib = ExternalToolCall::new("2", "mcp__oort__save_library_item");
    lib.raw_input = Some(json!({"title": "Note", "content": "hi"}));
    assert_eq!(call_name(&lib), crate::library::SAVE_LIBRARY_ITEM);
    assert_eq!(
        call_name(&ExternalToolCall::new("1", "Run cargo test")),
        "Run cargo test"
    );
}

#[test]
fn finds_bridge_call_ids() {
    let id = "oort_mcp_0193b2c4d5e6f708192a3b4c5d6e7f80";
    assert_eq!(
        bridge_call_id(&format!("Displayed inline_html widget {id} (id=w).")),
        Some(id)
    );
    assert_eq!(
        bridge_call_id(&format!("Updated canvas \"x\" (id=c, call {id}).")),
        Some(id)
    );
    assert_eq!(bridge_call_id("oort_mcp_short"), None);
    assert_eq!(bridge_call_id(&format!("{id}0")), None);
    assert_eq!(bridge_call_id("Displayed markdown widget."), None);
}

#[test]
fn renders_text_and_diffs() {
    let mut c = ExternalToolCall::new("1", "edit");
    c.content = vec![
        ExternalToolContent::Text("ok".into()),
        ExternalToolContent::Diff {
            path: PathBuf::from("a.rs"),
            old_text: Some("a\n".into()),
            new_text: "b\n".into(),
        },
    ];
    let r = render(&c);
    assert!(r.starts_with("ok\n"));
    assert!(r.contains("-a") && r.contains("+b"), "{r}");
}

#[test]
fn tool_local_image_paths_skip_shell_and_search_calls() {
    let listing = "/home/me/a.png\n[/home/me/b.jpg]\nnot a path\n/home/me/notes.txt";
    let mut read = ExternalToolCall::new("1", "View Image");
    read.kind = ExternalToolKind::Read;
    read.locations = vec![ExternalToolLocation::new("/home/me/a.png")];
    assert_eq!(
        super::tool_local_image_paths(&read, listing),
        vec!["/home/me/a.png".to_string(), "/home/me/b.jpg".to_string()]
    );
    for kind in [ExternalToolKind::Execute, ExternalToolKind::Search] {
        let mut c = ExternalToolCall::new("1", "find . -name '*.png'");
        c.kind = kind;
        c.locations = vec![ExternalToolLocation::new("/home/me/a.png")];
        assert!(super::tool_local_image_paths(&c, listing).is_empty());
    }
}

#[test]
fn local_image_helpers_handle_multibyte_utf8_across_byte_7() {
    // '不' occupies bytes 5..8, so byte index 7 is NOT a UTF-8 char boundary.
    let rendered = "12345不是文件路径\n[12345不可用.png]\nFILE:///tmp/ok.png";
    let mut read = ExternalToolCall::new("1", "Read file");
    read.kind = ExternalToolKind::Read;
    assert_eq!(
        super::tool_local_image_paths(&read, rendered),
        vec!["/tmp/ok.png".to_string()]
    );
    let md = "see [link](12345不.png) and ![ok](file:///tmp/pic.jpg)";
    let targets = super::local_image_targets(md);
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].1, "/tmp/pic.jpg");
}

#[test]
fn finds_local_non_image_file_links_with_lines() {
    let md = "[src](/home/me/main.go) [line](/home/me/a.rs:42:5) \
              [frag](file:///tmp/b.py#L18) ![skip](/home/me/not_img.go) \
              [api](/api/attachments/att_1) [share](/s/abc) [web](https://e.com/a.go)";
    let found: Vec<_> = super::local_file_targets(md)
        .into_iter()
        .map(|t| (t.path, t.is_image, t.line))
        .collect();
    assert_eq!(
        found,
        vec![
            ("/home/me/main.go".to_string(), false, None),
            ("/home/me/a.rs".to_string(), false, Some(42)),
            ("/tmp/b.py".to_string(), false, Some(18)),
        ]
    );
}

#[test]
fn messages_a_completed_turn_took_are_not_sent_again() {
    let user = |t: &str| Message::user(t);
    let history = [user("hello"), Message::assistant("hi"), user("/compact")];
    // Without a record (an older chat), all that came after the last answer.
    assert_eq!(super::unsent_from(&history, None), 2);
    assert_eq!(super::unsent_from(&history, Some(1)), 2);
    // `/compact` was taken but left no answer.
    assert_eq!(super::unsent_from(&history, Some(2)), 3);
    let next = [&history[..], &[user("next")]].concat();
    assert_eq!(super::unsent_from(&next, Some(2)), 3);
    // An answer counts even when the record is behind, and a record never points past the end.
    assert_eq!(super::unsent_from(&history, Some(-1)), 2);
    assert_eq!(super::unsent_from(&history[..1], Some(9)), 1);
}
