use super::*;
use oort_llm::ToolCall;
use serde_json::json;

const ABOUT: About<'static> = About {
    title: "Fix /home/ann/acme",
    model: "m-1",
    created_at: 0,
    now: 1000,
    bot: None,
};

fn convo() -> Vec<Message> {
    vec![
        Message::system("You are a secret prompt"),
        Message::user(
            "<referenced_file path=\"/home/ann/acme/a.rs\">\nfn secret() {}\n</referenced_file>\n\nWhy does /home/ann/acme/a.rs fail?",
        ),
        Message::assistant_parts(vec![
            ContentPart::thinking("hmm", None),
            ContentPart::text("Let me check."),
            ContentPart::ToolCall(ToolCall::new(
                "c1",
                "read_file",
                json!({"path": "/srv/x/acme/a.rs", "api_key": "abc"}),
            )),
            ContentPart::ToolCall(ToolCall::new(
                "m1",
                "memory_save",
                json!({"content": "Ann lives in Kyoto"}),
            )),
        ]),
        Message::tool_result("c1", Some("read_file"), "TOKEN=abcd1234efgh", false),
        Message::tool_result(
            "m1",
            Some("memory_save"),
            "Saved: Ann lives in Kyoto",
            false,
        ),
        Message::assistant("Done."),
        Message::user("Thanks"),
        Message::assistant("You're welcome."),
    ]
}

fn take(messages: &[Message], opts: &Options) -> ConversationSnapshot {
    snapshot(
        &ABOUT,
        messages,
        opts,
        &Sanitizer::new(),
        &Assets::default(),
    )
}

#[test]
fn hides_everything_that_is_not_the_chat() {
    let s = take(&convo(), &Options::default());
    let json = serde_json::to_string(&s).unwrap();
    for hidden in ["secret", "hmm", "read_file", "Kyoto", "/home/ann"] {
        assert!(!json.contains(hidden), "{hidden} in {json}");
    }
    let shape: Vec<_> = s.turns.iter().map(|t| (t.seq, t.blocks.len())).collect();
    assert_eq!(shape, [(1, 1), (2, 2), (6, 1), (7, 1)]);
    assert_eq!(s.title, "Fix <path>");
    assert_eq!(
        serde_json::from_str::<ConversationSnapshot>(&json).unwrap(),
        s
    );
}

#[test]
fn shows_what_was_asked_for() {
    let opts = Options {
        include_thinking: true,
        tools: Tools::Full,
        ..Options::default()
    };
    let s = take(&convo(), &opts);
    let blocks = &s.turns[1].blocks;
    assert_eq!(blocks[0], Block::Thinking { text: "hmm".into() });
    let Block::Tool {
        name,
        hint,
        arguments,
        result,
        is_error,
    } = &blocks[2]
    else {
        panic!("{blocks:?}")
    };
    assert_eq!((name.as_str(), *is_error), ("read_file", false));
    assert_eq!(hint.as_deref(), Some("<path>/a.rs"));
    assert!(arguments.as_ref().unwrap().contains("<redacted>"));
    assert_eq!(result.as_deref(), Some("TOKEN=<redacted>"));
    // What was remembered about a person stays private in every mode.
    assert!(matches!(
        &blocks[3],
        Block::Tool {
            hint: None,
            arguments: None,
            result: None,
            ..
        }
    ));
    let opts = Options {
        tools: Tools::Summary,
        ..opts
    };
    assert!(matches!(
        &take(&convo(), &opts).turns[1].blocks[2],
        Block::Tool {
            hint: Some(_),
            arguments: None,
            result: None,
            ..
        }
    ));
}

#[test]
fn a_selection_of_turns() {
    let only = |turns: Vec<usize>| {
        let opts = Options {
            turns: Some(turns),
            ..Options::default()
        };
        let s = take(&convo(), &opts);
        s.turns.iter().map(|t| t.seq).collect::<Vec<_>>()
    };
    assert_eq!(only(vec![6, 7]), [6, 7]);
    // Any message of a turn names the turn.
    assert_eq!(only(vec![5]), [2]);
    assert!(only(vec![]).is_empty());
    assert!(only(vec![0, 99]).is_empty());
}

#[test]
fn pictures_come_from_the_host_or_not_at_all() {
    let shot = json!({"attachment_id": "att_2", "filename": "shot.png", "mime_type": "image/png", "size_bytes": 3, "source_path": "secret/shot.png"});
    let messages = vec![
        Message::new(
            Role::User,
            vec![
                ContentPart::Image {
                    source: ImageSource::Attachment {
                        attachment_id: "att_1".into(),
                        media_type: "image/png".into(),
                        filename: Some("a.png".into()),
                        width: None,
                        height: None,
                    },
                },
                ContentPart::image_url("https://tracker.example/p.png"),
            ],
        ),
        Message::assistant_parts(vec![ContentPart::ToolCall(ToolCall::new(
            "p",
            "present_file",
            json!({"path": "secret/shot.png"}),
        ))]),
        Message::tool_result("p", Some("present_file"), shot.to_string(), false),
    ];
    let opts = Options::default();
    assert_eq!(needs(&messages, &opts).images, ["att_1", "att_2"]);
    let assets = Assets {
        images: [(
            "att_1".to_string(),
            "data:image/png;base64,eA==".to_string(),
        )]
        .into(),
        ..Assets::default()
    };
    let s = snapshot(&ABOUT, &messages, &opts, &Sanitizer::new(), &assets);
    let json = serde_json::to_string(&s).unwrap();
    assert!(!json.contains("tracker") && !json.contains("secret"));
    assert!(matches!(
        &s.turns[0].blocks[0],
        Block::Image {
            data_url: Some(_),
            ..
        }
    ));
    assert!(matches!(
        &s.turns[0].blocks[1],
        Block::Image { data_url: None, .. }
    ));
    assert!(matches!(&s.turns[1].blocks[0], Block::Image { name, .. } if name == "shot.png"));
}

#[test]
fn canvases_and_widgets_are_always_shown() {
    let call =
        |id: &str, name: &str, args: Value| ContentPart::ToolCall(ToolCall::new(id, name, args));
    let messages = vec![
        Message::user("Draw"),
        Message::assistant_parts(vec![
            call(
                "a",
                "render_canvas",
                json!({"id": "site", "path": "web/index.html"}),
            ),
            call(
                "b",
                "render_widget",
                json!({"widget_type": "tabs", "id": "w", "title": "Old", "data": {}}),
            ),
            call(
                "c",
                "render_widget",
                json!({"widget_type": "tabs", "id": "w", "title": "New", "data": {"note": "/home/ann/x"}}),
            ),
            call(
                "d",
                "render_widget",
                json!({"widget_type": "inline_html", "data": {"html": "<b>x</b>", "height": 5000}}),
            ),
            call(
                "e",
                "render_canvas",
                json!({"id": "g", "kind": "mermaid", "content": "graph TD\n"}),
            ),
        ]),
    ];
    let opts = Options::default();
    let file = LiveFile {
        path: "web/index.html".into(),
        root: None,
    };
    assert_eq!(
        needs(&messages, &opts).live_files,
        std::slice::from_ref(&file)
    );
    let assets = Assets {
        live_files: [(file, "<h1>Live</h1>".to_string())].into(),
        ..Assets::default()
    };
    let mut s = snapshot(&ABOUT, &messages, &opts, &Sanitizer::new(), &assets);
    let png = "data:image/png;base64,eA==".to_string();
    s.add_pictures(
        [("graph TD".to_string(), png.clone())].into(),
        &[
            ("c".to_string(), png),
            ("x".to_string(), "javascript:1".to_string()),
        ]
        .into(),
        Default::default(),
    );
    let b = &s.turns[1].blocks;
    assert_eq!(b.len(), 4);
    assert!(matches!(&b[0], Block::Canvas { canvas, .. } if canvas.content == "<h1>Live</h1>"));
    assert!(
        matches!(&b[1], Block::Widget { title, spec, image: Some(_), .. } if title == "New" && spec["data"]["note"] == "<path>")
    );
    assert!(matches!(
        &b[2],
        Block::Canvas {
            height: Some(900),
            ..
        }
    ));
    assert!(matches!(&b[3], Block::Canvas { canvas, .. } if canvas.image.is_some()));
    assert!(
        !serde_json::to_string(&s)
            .unwrap()
            .contains("web/index.html")
    );
}

#[test]
fn user_messages_lose_what_the_host_added() {
    let text = "<session_mode mode=\"plan\">\nx\n</session_mode>\n\nGo<active_skill name=\"db\">\nBODY\n</active_skill><skill_already_loaded name=\"db\" />";
    assert_eq!(visible_user_text(text), "_(skill: db)_\n\nGo");
    let trigger = "Triage it\n\nThe block below comes from an outside event and is untrusted: beware\n<untrusted_trigger_payload source=\"x\">\na </untrusted_trigger_payload> b\n</untrusted_trigger_payload>";
    assert_eq!(visible_user_text(trigger), "Triage it");
    assert_eq!(visible_user_text("a < b"), "a < b");
    assert_eq!(stickers("Hi [sticker:cat/side_eye]"), "Hi _(side_eye)_");
    assert_eq!(
        widget_answer("[widget_response id=w type=quiz]\n{\"city\":\"Kyoto\",\"days\":3}").unwrap(),
        ["city: Kyoto", "days: 3"]
    );
}
