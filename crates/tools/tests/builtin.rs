//! Builtin tool behavior: workspace sandbox, command timeout/cancellation, web fetch, time, plan.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use oort_agent::testing::{MockModel, MockTurn};
use oort_agent::{
    Agent, AgentEvent, FrozenToolset, Inbox, OutputGuard, OutputLimits, PlanStatus, PlanStep,
    ReadToolOutput, StepOutcome, StoreError, ToolContext, ToolExecutor, ToolOutput, ToolOutputBlob,
    ToolOutputBlobStore,
};
use oort_llm::{ContentPart, Message, ToolCall};
use oort_tools::builtin::utilities::{WebFetchOptions, is_blocked};
use oort_tools::builtin::workspace::CommandOptions;
use oort_tools::{BuiltinContext, Group, PlanSink, executor, preview};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn temp_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("oort-tools-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn ctx_with_root(root: &Path) -> BuiltinContext {
    BuiltinContext {
        workspace_root: Some(root.to_path_buf()),
        commands: CommandOptions {
            default_timeout: Duration::from_secs(10),
            max_timeout: Duration::from_secs(10),
            max_output_bytes: 8 * 1024 * 1024,
        },
        web: WebFetchOptions {
            allow_private: true,
            ..Default::default()
        },
        ..Default::default()
    }
}

async fn call(ex: &dyn ToolExecutor, name: &str, args: Value) -> Result<ToolOutput, String> {
    call_with(ex, name, args, CancellationToken::new()).await
}

async fn call_with(
    ex: &dyn ToolExecutor,
    name: &str,
    args: Value,
    cancel: CancellationToken,
) -> Result<ToolOutput, String> {
    let c = ToolCall {
        id: "c".into(),
        name: name.into(),
        arguments: args,
        signature: None,
    };
    ex.execute(&c, ToolContext::new("c", cancel))
        .await
        .map_err(|e| e.to_string())
}

#[tokio::test]
async fn workspace_sandbox_rejects_traversal_and_symlink_escapes() {
    let root = temp_root("sandbox");
    let outside = temp_root("outside");
    std::fs::write(outside.join("secret.txt"), "TOP SECRET").unwrap();
    std::fs::write(root.join("a.txt"), "one\ntwo\nthree\nfour\n").unwrap();
    std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("link.txt")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("outdir")).unwrap();
    std::fs::write(root.join("bin.dat"), [0u8, 1, 2, 3]).unwrap();
    let ex = executor(&[Group::Workspace], &ctx_with_root(&root)).unwrap();

    // Reads: inside works with line ranges; escapes are rejected.
    let out = call(
        &ex,
        "read_file",
        json!({ "path": "a.txt", "offset": 2, "limit": 2 }),
    )
    .await
    .unwrap();
    assert!(
        out.content.contains("2 | two")
            && out.content.contains("3 | three")
            && !out.content.contains("4 | four"),
        "{}",
        out.content
    );
    let escapes = ["../outside/secret.txt", "link.txt", "outdir/secret.txt"];
    for p in escapes {
        let e = call(&ex, "read_file", json!({ "path": p }))
            .await
            .unwrap_err();
        assert!(
            e.contains("outside the workspace") || e.contains("No such file"),
            "{p}: {e}"
        );
    }
    let abs = call(
        &ex,
        "read_file",
        json!({ "path": outside.join("secret.txt") }),
    )
    .await
    .unwrap_err();
    assert!(abs.contains("outside the workspace"), "{abs}");
    assert!(
        call(&ex, "read_file", json!({ "path": "bin.dat" }))
            .await
            .unwrap_err()
            .contains("binary")
    );

    // Writes: nested creation works; traversal, symlinked files and symlinked dirs are refused.
    call(
        &ex,
        "write_file",
        json!({ "path": "new/dir/b.txt", "content": "hello\n" }),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("new/dir/b.txt")).unwrap(),
        "hello\n"
    );
    for p in [
        "../evil.txt",
        "link.txt",
        "outdir/evil.txt",
        "new/../../evil.txt",
    ] {
        let e = call(&ex, "write_file", json!({ "path": p, "content": "x" }))
            .await
            .unwrap_err();
        assert!(
            e.contains("outside the workspace") || e.contains("symbolic link"),
            "{p}: {e}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(outside.join("secret.txt")).unwrap(),
        "TOP SECRET"
    );
    assert!(!outside.join("evil.txt").exists());

    // Exact-match edits.
    call(
        &ex,
        "write_file",
        json!({ "path": "a.txt", "old_string": "two", "new_string": "TWO" }),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "one\nTWO\nthree\nfour\n"
    );
    let e = call(
        &ex,
        "write_file",
        json!({ "path": "a.txt", "old_string": "missing", "new_string": "x" }),
    )
    .await
    .unwrap_err();
    assert!(e.contains("not found"));

    // The approval preview is a diff of what would change, computed without writing.
    let pv = preview(
        "write_file",
        &json!({ "path": "a.txt", "old_string": "three", "new_string": "3" }),
        &ctx_with_root(&root),
    )
    .await
    .unwrap();
    let diff = pv["diff"].as_str().unwrap();
    assert!(
        diff.contains("-three") && diff.contains("+3") && diff.contains("a/a.txt"),
        "{diff}"
    );
    assert!(
        std::fs::read_to_string(root.join("a.txt"))
            .unwrap()
            .contains("three")
    );
    let pv = preview(
        "write_file",
        &json!({ "path": "../x", "content": "x" }),
        &ctx_with_root(&root),
    )
    .await
    .unwrap();
    assert_eq!(pv["kind"], "error");
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks existence.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[tokio::test]
async fn run_command_output_timeout_and_cancellation_kill_the_process_group() {
    let root = temp_root("cmd");
    let mut ctx = ctx_with_root(&root);
    let ex = executor(&[Group::Workspace], &ctx).unwrap();

    let ok = call(
        &ex,
        "run_command",
        json!({ "command": "echo hi; echo oops >&2; pwd" }),
    )
    .await
    .unwrap();
    assert_eq!(
        ok.content,
        format!(
            "exit_code: 0, timed_out: false\n[stdout]\nhi\n{}\n\n[stderr]\noops\n",
            root.display()
        )
    );
    let fail = call(&ex, "run_command", json!({ "command": "exit 3" }))
        .await
        .unwrap();
    assert!(fail.is_error && fail.content.contains("exit_code: 3"));

    // Timeout: the shell and its background child are killed.
    ctx.commands.max_timeout = Duration::from_secs(1);
    let ex = executor(&[Group::Workspace], &ctx).unwrap();
    let started = Instant::now();
    let t = call(
        &ex,
        "run_command",
        json!({ "command": "sleep 30 & echo $! > bg.pid; wait" }),
    )
    .await
    .unwrap();
    assert!(
        t.is_error && t.content.contains("Timed out"),
        "{}",
        t.content
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    let bg: i32 = std::fs::read_to_string(root.join("bg.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!alive(bg), "background child killed with the group");

    // Cancellation (interrupt / stop): same.
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        c2.cancel();
    });
    let started = Instant::now();
    let e = call_with(
        &ex,
        "run_command",
        json!({ "command": "echo $$ > sh.pid; sleep 30 & echo $! > bg2.pid; wait" }),
        cancel,
    )
    .await
    .unwrap_err();
    assert_eq!(e, "cancelled");
    assert!(started.elapsed() < Duration::from_secs(3));
    tokio::time::sleep(Duration::from_millis(200)).await;
    for f in ["sh.pid", "bg2.pid"] {
        let pid: i32 = std::fs::read_to_string(root.join(f))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(!alive(pid), "{f} killed");
    }

    let pv = preview(
        "run_command",
        &json!({ "command": "cargo test", "timeout_secs": 99 }),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(pv["command"], "cargo test");
    assert_eq!(pv["cwd"], root.display().to_string());
    assert_eq!(pv["timeout_secs"], 1, "capped by max_timeout");
}

#[tokio::test]
async fn workspace_group_needs_a_root() {
    assert!(executor(&[Group::Workspace], &BuiltinContext::default()).is_err());
}

async fn web_server() -> String {
    use axum::http::header;
    use axum::response::{IntoResponse, Redirect};
    use axum::routing::get;
    let long = format!(
        "<html><head><title>Long</title></head><body><p>{}</p></body></html>",
        "word ".repeat(500)
    );
    let app = axum::Router::new()
        .route("/page", get(|| async {
            ([(header::CONTENT_TYPE, "text/html; charset=utf-8")],
             "<html><head><title>Hello Page</title><script>evil()</script></head><body><h2>Section</h2><p>Some <a href=\"/next\">link</a> text.</p></body></html>")
        }))
        .route("/long", get(move || { let l = long.clone(); async move { ([(header::CONTENT_TYPE, "text/html")], l) } }))
        .route("/moved", get(|| async { Redirect::temporary("/page") }))
        .route("/json", get(|| async { axum::Json(json!({ "a": 1 })) }))
        .route(
            "/big-json",
            get(|| async {
                let items: Vec<Value> = (0..500)
                    .map(|i| json!({ "id": i, "title": format!("issue {i}"), "body": "b".repeat(200) }))
                    .collect();
                axum::Json(json!({ "items": items }))
            }),
        )
        .route("/img", get(|| async { ([(header::CONTENT_TYPE, "image/png")], vec![0u8, 1, 2]).into_response() }))
        .route("/missing", get(|| async { (axum::http::StatusCode::NOT_FOUND, "nope") }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

#[tokio::test]
async fn web_fetch_converts_trims_follows_redirects_and_blocks_private_targets() {
    let base = web_server().await;
    let root = temp_root("web");
    let ex = executor(&[Group::Utilities], &ctx_with_root(&root)).unwrap();

    let page = call(&ex, "web_fetch", json!({ "url": format!("{base}/page") }))
        .await
        .unwrap();
    assert!(
        page.content.contains("# Hello Page") && page.content.contains("## Section"),
        "{}",
        page.content
    );
    assert!(page.content.contains(&format!("[link]({base}/next)")));
    assert!(!page.content.contains("evil"));
    let moved = call(&ex, "web_fetch", json!({ "url": format!("{base}/moved") }))
        .await
        .unwrap();
    assert!(moved.content.contains("Hello Page") && moved.content.contains("/page"));
    // Long pages come back whole: shortening them is the engine's job.
    let long = call(&ex, "web_fetch", json!({ "url": format!("{base}/long") }))
        .await
        .unwrap();
    assert_eq!(long.content.matches("word").count(), 500);
    // Only the memory limit cuts a response.
    let mut capped = ctx_with_root(&root);
    capped.web.max_bytes = 100;
    let capped = executor(&[Group::Utilities], &capped).unwrap();
    let cut = call(
        &capped,
        "web_fetch",
        json!({ "url": format!("{base}/long") }),
    )
    .await
    .unwrap();
    assert!(cut.content.len() < 300, "{}", cut.content);
    assert!(cut.content.contains("cut off after 100 bytes"));
    assert!(
        call(&ex, "web_fetch", json!({ "url": format!("{base}/json") }))
            .await
            .unwrap()
            .content
            .contains("\"a\":1")
    );
    assert!(
        call(&ex, "web_fetch", json!({ "url": format!("{base}/img") }))
            .await
            .unwrap_err()
            .contains("not a text page")
    );
    assert!(
        call(
            &ex,
            "web_fetch",
            json!({ "url": format!("{base}/missing") })
        )
        .await
        .unwrap_err()
        .contains("404")
    );
    assert!(
        call(&ex, "web_fetch", json!({ "url": "file:///etc/passwd" }))
            .await
            .unwrap_err()
            .contains("only http")
    );

    // Default options: loopback and private addresses are refused (SSRF).
    let strict = executor(&[Group::Utilities], &BuiltinContext::default()).unwrap();
    let e = call(
        &strict,
        "web_fetch",
        json!({ "url": format!("{base}/page") }),
    )
    .await
    .unwrap_err();
    assert!(e.contains("local or private"), "{e}");
    for ip in [
        "127.0.0.1",
        "10.1.2.3",
        "172.16.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "0.0.0.0",
        "::1",
        "fd00::1",
        "fe80::1",
        "::ffff:127.0.0.1",
    ] {
        assert!(is_blocked(ip.parse().unwrap()), "{ip}");
    }
    for ip in ["93.184.216.34", "1.1.1.1", "2606:4700:4700::1111"] {
        assert!(!is_blocked(ip.parse().unwrap()), "{ip}");
    }
}

#[tokio::test]
async fn current_time_and_plan_updates() {
    #[derive(Default)]
    struct Sink(Mutex<Vec<Vec<PlanStep>>>);
    impl PlanSink for Sink {
        fn publish(&self, steps: Vec<PlanStep>) {
            self.0.lock().unwrap().push(steps);
        }
    }
    let sink = Arc::new(Sink::default());
    let ctx = BuiltinContext {
        plan: Some(sink.clone()),
        ..Default::default()
    };
    let ex = executor(&[Group::Utilities, Group::CoreUx], &ctx).unwrap();

    let t: Value =
        serde_json::from_str(&call(&ex, "current_time", json!({})).await.unwrap().content).unwrap();
    assert!(t["utc"].as_str().unwrap().ends_with('Z'));
    assert!(t["unix_ms"].as_i64().unwrap() > 1_700_000_000_000);
    assert!(t["utc_offset"].as_str().unwrap().contains(':'));

    let out = call(
        &ex,
        "update_plan",
        json!({ "steps": [
        { "id": "1", "title": "Read", "status": "done" },
        { "id": "2", "title": "Fix", "status": "in_progress" },
        { "id": "3", "title": "Test", "status": "pending" }
    ] }),
    )
    .await
    .unwrap();
    assert_eq!(out.content, "Plan updated: 1/3 done, now: Fix.");
    let got = sink.0.lock().unwrap().clone();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0][1].status, PlanStatus::InProgress);
    assert!(
        call(&ex, "update_plan", json!({ "steps": [] }))
            .await
            .is_err()
    );
    assert!(
        call(
            &ex,
            "update_plan",
            json!({ "steps": [{ "id": "1", "title": "x", "status": "maybe" }] })
        )
        .await
        .is_err()
    );
    // ask_user never runs on its own.
    assert!(
        call(&ex, "ask_user", json!({ "question": "?" }))
            .await
            .unwrap_err()
            .contains("answered by the user")
    );
}

#[tokio::test]
async fn read_file_pagination_and_search_in_file_sandbox() {
    let root = temp_root("read-search");
    let big: String = (1..=250)
        .map(|i| {
            if i == 180 {
                format!("line {i}: NEEDLE_TOKEN_42 found here\n")
            } else {
                format!("line {i}: ordinary content\n")
            }
        })
        .collect();
    std::fs::write(root.join("big.txt"), &big).unwrap();

    let ex = executor(&[Group::Workspace], &ctx_with_root(&root)).unwrap();

    // Default pagination (limit 200) includes structured continuation hint
    let page1 = call(&ex, "read_file", json!({ "path": "big.txt" }))
        .await
        .unwrap();
    assert!(page1.content.contains("   1 | line 1:"));
    assert!(page1.content.contains(" 200 | line 200:"));
    assert!(!page1.content.contains(" 201 | line 201:"));
    assert!(page1.content.contains("offset=201"));
    assert!(page1.content.contains("search_in_file"));

    // Continue from offset=201
    let page2 = call(
        &ex,
        "read_file",
        json!({ "path": "big.txt", "offset": 201, "limit": 200 }),
    )
    .await
    .unwrap();
    assert!(page2.content.contains(" 201 | line 201:"));
    assert!(page2.content.contains(" 250 | line 250:"));
    assert!(!page2.content.contains("offset=251"));

    // search_in_file locates needle with context lines
    let found = call(
        &ex,
        "search_in_file",
        json!({ "path": "big.txt", "pattern": "NEEDLE_TOKEN_\\d+", "context_lines": 1 }),
    )
    .await
    .unwrap();
    assert!(found.content.contains("> 180 | line 180: NEEDLE_TOKEN_42"));
    assert!(found.content.contains("  179 | line 179:"));
    assert!(found.content.contains("  181 | line 181:"));

    // Sandbox rejects path traversal
    let esc = call(
        &ex,
        "search_in_file",
        json!({ "path": "../outside.txt", "pattern": "x" }),
    )
    .await
    .unwrap_err();
    assert!(
        esc.contains("outside") || esc.contains("No such file"),
        "unexpected error: {esc}"
    );
}

#[derive(Default)]
struct MemBlobs(Mutex<HashMap<String, ToolOutputBlob>>);

#[async_trait::async_trait]
impl ToolOutputBlobStore for MemBlobs {
    async fn save_tool_output_blob(&self, blob: &ToolOutputBlob) -> Result<(), StoreError> {
        self.0.lock().unwrap().insert(blob.id.clone(), blob.clone());
        Ok(())
    }
    async fn get_tool_output_blob(&self, id: &str) -> Result<Option<ToolOutputBlob>, StoreError> {
        Ok(self.0.lock().unwrap().get(id).cloned())
    }
    async fn can_access_blob(
        &self,
        session_id: &str,
        blob_session_id: &str,
    ) -> Result<bool, StoreError> {
        Ok(session_id == blob_session_id)
    }
}

/// What the engine did with one tool call.
struct Guarded {
    /// The result as committed to history.
    content: String,
    /// `(original_bytes, sent_bytes, output_id)` of the truncation event.
    event: (usize, usize, String),
    blobs: Arc<MemBlobs>,
}

/// Runs one call through the agent loop with the default output limits.
async fn run_guarded(ex: impl ToolExecutor + 'static, name: &str, args: Value) -> Guarded {
    let model = MockModel::new(vec![
        MockTurn::tools(&[("c", name, &args.to_string())], 100),
        MockTurn::text("done", 200),
    ]);
    let blobs = Arc::new(MemBlobs::default());
    let (tx, mut rx) = mpsc::channel(1024);
    let agent = Agent::builder(model, Arc::new(ex))
        .output_guard(OutputGuard::new(OutputLimits::default()).with_cache(blobs.clone(), "s"))
        .events(tx)
        .build()
        .unwrap();
    let mut state = agent.new_state("system", vec![Message::user("go")]);
    let mut inbox = Inbox::detached();
    // Live output chunks fill the channel unless somebody reads them.
    let events = tokio::spawn(async move {
        let mut seen = Vec::new();
        while let Some(e) = rx.recv().await {
            if let AgentEvent::ToolOutputTruncated {
                original_bytes,
                sent_bytes,
                output_id,
                ..
            } = e
            {
                seen.push((original_bytes, sent_bytes, output_id.expect("cached")));
            }
        }
        seen
    });
    while agent.step(&mut state, &mut inbox).await.unwrap() == StepOutcome::Continue {}
    let content = state
        .messages()
        .iter()
        .flat_map(|m| &m.content)
        .find_map(|p| match p {
            ContentPart::ToolResult(r) => Some(r.content.clone()),
            _ => None,
        })
        .expect("a tool result");
    drop(agent);
    let mut seen = events.await.unwrap();
    assert_eq!(seen.len(), 1, "one truncation event");
    Guarded {
        content,
        event: seen.remove(0),
        blobs,
    }
}

async fn read(blobs: &Arc<MemBlobs>, session: &str, args: Value) -> Result<ToolOutput, String> {
    let reader = oort_agent::LocalToolExecutor::new().with_tool(Arc::new(ReadToolOutput::new(
        blobs.clone(),
        Some(session.to_string()),
        32 * 1024,
    )));
    call(&reader, "read_tool_output", args).await
}

#[tokio::test]
async fn large_json_from_web_fetch_is_outlined_cached_and_queryable() {
    let base = web_server().await;
    let root = temp_root("big_json");
    let ex = executor(&[Group::Utilities], &ctx_with_root(&root)).unwrap();
    let out = run_guarded(
        ex,
        "web_fetch",
        json!({ "url": format!("{base}/big-json") }),
    )
    .await;

    assert!(
        out.content.starts_with("[JSON output truncated"),
        "{}",
        out.content
    );
    assert!(
        out.content.contains(".items: array[500] of object"),
        "{}",
        out.content
    );
    let (original, sent, id) = &out.event;
    assert!(*original > 100_000);
    assert_eq!(*sent, out.content.len());
    assert!(out.content.contains(&format!("id=\"{id}\"")));

    let found = read(
        &out.blobs,
        "s",
        json!({ "id": id, "json_path": "$.items[?@.id == 321]", "fields": ["id", "title"] }),
    )
    .await
    .unwrap();
    assert!(
        found.content.contains(r#"{"id":321,"title":"issue 321"}"#),
        "{}",
        found.content
    );
    let denied = read(&out.blobs, "other", json!({ "id": id }))
        .await
        .unwrap_err();
    assert!(denied.contains("access denied"), "{denied}");
}

#[tokio::test]
async fn long_run_command_output_keeps_head_and_tail_and_is_cached() {
    let root = temp_root("long_cmd");
    let ex = executor(&[Group::Workspace], &ctx_with_root(&root)).unwrap();
    let out = run_guarded(
        ex,
        "run_command",
        json!({ "command": "echo HEAD_MARKER; seq 1 20000; echo MIDDLE_SECRET; seq 20001 40000; echo TAIL_ERROR_MARKER; exit 1" }),
    )
    .await;

    assert!(out.content.contains("exit_code: 1"), "{}", out.content);
    assert!(out.content.contains("HEAD_MARKER"));
    assert!(out.content.contains("TAIL_ERROR_MARKER"));
    assert!(!out.content.contains("MIDDLE_SECRET"));
    assert!(out.content.len() <= OutputLimits::default().per_call_bytes);
    let (original, sent, id) = &out.event;
    assert!(*original > 200_000);
    assert_eq!(*sent, out.content.len());

    let found = read(
        &out.blobs,
        "s",
        json!({ "id": id, "grep": "MIDDLE_SECRET" }),
    )
    .await
    .unwrap();
    assert!(found.content.contains("MIDDLE_SECRET"), "{}", found.content);
    let page = read(
        &out.blobs,
        "s",
        json!({ "id": id, "offset": 4000, "limit": 2000 }),
    )
    .await
    .unwrap();
    assert!(page.content.contains("Showing chars 4000-6000"));
}

#[tokio::test]
async fn run_command_holds_only_the_head_and_tail_of_endless_output() {
    let root = temp_root("flood");
    let mut ctx = ctx_with_root(&root);
    ctx.commands.max_output_bytes = 16 * 1024;
    let ex = executor(&[Group::Workspace], &ctx).unwrap();
    let out = call(
        &ex,
        "run_command",
        json!({ "command": "echo FIRST; seq 1 200000; echo LAST; seq 1 200000 >&2" }),
    )
    .await
    .unwrap();
    assert!(out.content.len() <= 16 * 1024, "{}", out.content.len());
    assert!(out.content.contains("FIRST") && out.content.contains("LAST"));
    assert!(out.content.contains("bytes dropped"));
}

#[tokio::test]
async fn run_command_streams_live_output_chunks() {
    let root = temp_root("stream_cmd");
    let ex = executor(&[Group::Workspace], &ctx_with_root(&root)).unwrap();
    let chunks = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
    let chunks_cb = std::sync::Arc::clone(&chunks);
    let c = ToolCall {
        id: "call_stream".into(),
        name: "run_command".into(),
        arguments: json!({
            "command": "echo first-line; sleep 0.05; echo err-line >&2; echo second-line"
        }),
        signature: None,
    };
    let ctx = ToolContext::new("call_stream", CancellationToken::new()).with_output(
        oort_agent::ToolOutputSink::new(move |stream, delta| {
            chunks_cb
                .lock()
                .unwrap()
                .push((stream.to_string(), delta.to_string()));
        }),
    );
    let out = ex.execute(&c, ctx).await.unwrap();
    assert!(!out.is_error, "unexpected error: {}", out.content);
    let recorded = chunks.lock().unwrap();
    let stdout_all: String = recorded
        .iter()
        .filter(|(s, _)| s == "stdout")
        .map(|(_, d)| d.as_str())
        .collect();
    let stderr_all: String = recorded
        .iter()
        .filter(|(s, _)| s == "stderr")
        .map(|(_, d)| d.as_str())
        .collect();
    assert!(stdout_all.contains("first-line"), "stdout={stdout_all:?}");
    assert!(stdout_all.contains("second-line"), "stdout={stdout_all:?}");
    assert!(stderr_all.contains("err-line"), "stderr={stderr_all:?}");
}

#[tokio::test]
async fn background_task_lifecycle_start_list_read_and_stop() {
    let root = temp_root("bg_tasks");
    let ex = executor(&[Group::Workspace], &ctx_with_root(&root)).unwrap();

    // 1. Start background task
    let start_out = call(
        &ex,
        "run_command",
        json!({
            "command": "echo tick-1; sleep 0.15; echo tick-2; sleep 30",
            "background": true
        }),
    )
    .await
    .unwrap();
    assert!(!start_out.is_error, "{}", start_out.content);
    let started: Value = serde_json::from_str(&start_out.content).unwrap();
    let task_id = started["task_id"].as_str().unwrap().to_string();
    assert_eq!(started["status"], "running");

    // 2. List background tasks
    let list_out = call(&ex, "list_background_tasks", json!({})).await.unwrap();
    let listed: Value = serde_json::from_str(&list_out.content).unwrap();
    let tasks = listed["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["task_id"], task_id);
    assert_eq!(tasks[0]["status"], "running");

    // 3. Read first chunk (waiting up to 2s for tick-1)
    let read1_out = call(
        &ex,
        "read_background_task",
        json!({ "task_id": task_id, "offset": 0, "wait_secs": 2 }),
    )
    .await
    .unwrap();
    let read1: Value = serde_json::from_str(&read1_out.content).unwrap();
    let mut combined = read1["output"].as_str().unwrap().to_string();
    let mut next_offset = read1["next_offset"].as_u64().unwrap();
    if !combined.contains("tick-2") {
        let read2_out = call(
            &ex,
            "read_background_task",
            json!({ "task_id": task_id, "offset": next_offset, "wait_secs": 2 }),
        )
        .await
        .unwrap();
        let read2: Value = serde_json::from_str(&read2_out.content).unwrap();
        combined.push_str(read2["output"].as_str().unwrap());
        next_offset = read2["next_offset"].as_u64().unwrap();
    }
    assert!(combined.contains("tick-1"), "combined={combined:?}");
    assert!(combined.contains("tick-2"), "combined={combined:?}");
    assert!(next_offset > 0);

    // 4. Stop background task
    let stop_out = call(&ex, "stop_background_task", json!({ "task_id": task_id }))
        .await
        .unwrap();
    let stopped: Value = serde_json::from_str(&stop_out.content).unwrap();
    assert_eq!(stopped["status"], "stopped");
}

#[tokio::test]
async fn edit_file_requires_a_unique_match_and_previews_a_diff() {
    let root = temp_root("edit");
    let outside = temp_root("edit-outside");
    std::fs::write(outside.join("secret.txt"), "TOP SECRET").unwrap();
    std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("link.txt")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("outdir")).unwrap();
    std::fs::write(root.join("a.txt"), "x = 1\ny = 2\nx = 1\n").unwrap();
    std::fs::write(root.join("latin1.txt"), b"caf\xe9\n").unwrap();
    let ctx = ctx_with_root(&root);
    let ex = executor(&[Group::Workspace], &ctx).unwrap();
    let edit = |path: &str, old: &str, new: &str| json!({ "path": path, "old_text": old, "new_text": new });
    let read = || std::fs::read_to_string(root.join("a.txt")).unwrap();

    // Ambiguous, missing, empty and no-op edits change nothing.
    for (old, new, expected) in [
        ("x = 1", "x = 3", "occurs 2 times"),
        ("z", "w", "not found"),
        ("", "w", "must not be empty"),
        ("y = 2", "y = 2", "identical"),
    ] {
        let e = call(&ex, "edit_file", edit("a.txt", old, new))
            .await
            .unwrap_err();
        assert!(e.contains(expected), "{old}: {e}");
    }
    assert_eq!(read(), "x = 1\ny = 2\nx = 1\n");

    let pv = preview("edit_file", &edit("a.txt", "y = 2", "y = 5"), &ctx)
        .await
        .unwrap();
    assert_eq!(pv["kind"], "diff");
    let diff = pv["diff"].as_str().unwrap();
    assert!(diff.contains("-y = 2") && diff.contains("+y = 5"), "{diff}");
    assert!(read().contains("y = 2"));
    let pv = preview("edit_file", &edit("a.txt", "x = 1", "x = 3"), &ctx)
        .await
        .unwrap();
    assert_eq!(pv["kind"], "error");

    call(&ex, "edit_file", edit("a.txt", "y = 2", "y = 5"))
        .await
        .unwrap();
    let mut all = edit("a.txt", "x = 1", "x = 3");
    all["replace_all"] = json!(true);
    let out = call(&ex, "edit_file", all).await.unwrap();
    assert!(out.content.contains("Edited a.txt (+2"), "{}", out.content);
    assert_eq!(read(), "x = 3\ny = 5\nx = 3\n");

    for p in [
        "../edit-outside/secret.txt",
        "link.txt",
        "outdir/secret.txt",
        "nope.txt",
        "latin1.txt",
    ] {
        assert!(
            call(&ex, "edit_file", edit(p, "SECRET", "x"))
                .await
                .is_err(),
            "{p}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(outside.join("secret.txt")).unwrap(),
        "TOP SECRET"
    );
    assert_eq!(
        std::fs::read(root.join("latin1.txt")).unwrap(),
        b"caf\xe9\n"
    );
}

#[tokio::test]
async fn a_root_reached_through_a_symlink_still_holds_its_own_files() {
    let real = temp_root("linked-real");
    std::fs::create_dir_all(real.join("src")).unwrap();
    std::fs::write(real.join("src/lib.rs"), "needle\n").unwrap();
    std::fs::write(real.join("README.md"), "hi\n").unwrap();
    let link = temp_root("linked").join("project");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let ex = executor(&[Group::Workspace], &ctx_with_root(&link)).unwrap();

    assert_eq!(
        call(&ex, "glob", json!({ "pattern": "*" }))
            .await
            .unwrap()
            .content,
        "README.md"
    );
    assert_eq!(
        call(&ex, "glob", json!({ "pattern": "**/*.rs", "path": "." }))
            .await
            .unwrap()
            .content,
        "src/lib.rs"
    );
    assert!(
        call(&ex, "read_file", json!({ "path": "src/lib.rs" }))
            .await
            .unwrap()
            .content
            .contains("needle")
    );
    call(
        &ex,
        "write_file",
        json!({ "path": "src/new.rs", "content": "x\n" }),
    )
    .await
    .unwrap();
    assert!(real.join("src/new.rs").exists());
    assert!(
        call(&ex, "glob", json!({ "pattern": "*", "path": ".." }))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn glob_and_grep_files_respect_ignores_and_stay_inside_the_root() {
    let root = temp_root("search");
    let outside = temp_root("search-outside");
    std::fs::write(outside.join("secret.rs"), "needle outside\n").unwrap();
    for dir in ["src/deep", "target", ".git", ".github"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    for (path, text) in [
        (".gitignore", "target/\n*.log\n"),
        ("main.rs", "fn main() {}\n// needle top\n"),
        ("src/lib.rs", "one\nNeedle two\nthree\nneedle four\nfive\n"),
        ("src/deep/mod.rs", "needle deep (x)\n"),
        ("src/notes.md", "needle notes\n"),
        ("src/debug.log", "needle log\n"),
        ("target/out.rs", "needle built\n"),
        (".git/config", "needle git\n"),
        (".github/ci.yml", "needle ci\n"),
    ] {
        std::fs::write(root.join(path), text).unwrap();
    }
    std::fs::write(root.join("bin.rs"), b"needle\0binary").unwrap();
    std::os::unix::fs::symlink(outside.join("secret.rs"), root.join("link.rs")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("outdir")).unwrap();
    let ex = executor(&[Group::Workspace], &ctx_with_root(&root)).unwrap();
    let frozen = FrozenToolset::freeze(&ex).unwrap();
    assert!(frozen.is_read_only("glob") && frozen.is_read_only("grep_files"));
    assert!(!frozen.is_read_only("edit_file"));
    let run = |name: &'static str, args: serde_json::Value| {
        let ex = &ex;
        async move { call(ex, name, args).await.unwrap().content }
    };

    assert_eq!(
        run("glob", json!({ "pattern": "**/*.rs" })).await,
        "bin.rs\nmain.rs\nsrc/deep/mod.rs\nsrc/lib.rs"
    );
    assert_eq!(
        run("glob", json!({ "pattern": "*.rs", "path": "src" })).await,
        "src/lib.rs"
    );
    let capped = run("glob", json!({ "pattern": "**/*.rs", "max_results": 1 })).await;
    assert!(capped.starts_with("bin.rs\n[... 3 more"), "{capped}");

    let all = run("grep_files", json!({ "pattern": "needle" })).await;
    assert_eq!(
        all,
        ".github/ci.yml:1: needle ci\n\
         main.rs:2: // needle top\n\
         src/deep/mod.rs:1: needle deep (x)\n\
         src/lib.rs:4: needle four\n\
         src/notes.md:1: needle notes\n"
    );
    let filtered = run(
        "grep_files",
        json!({ "pattern": "NEEDLE", "case_sensitive": false, "path": "src",
                "include": "*.rs", "context_lines": 1 }),
    )
    .await;
    assert_eq!(
        filtered,
        "src/deep/mod.rs:1: needle deep (x)\n\
         --\n\
         src/lib.rs-1- one\n\
         src/lib.rs:2: Needle two\n\
         src/lib.rs-3- three\n\
         src/lib.rs:4: needle four\n\
         src/lib.rs-5- five\n"
    );
    let literal = run(
        "grep_files",
        json!({ "pattern": "(x)", "literal": true, "include": "src/**/*.rs" }),
    )
    .await;
    assert_eq!(literal, "src/deep/mod.rs:1: needle deep (x)\n");
    let capped = run(
        "grep_files",
        json!({ "pattern": "needle", "max_matches": 2 }),
    )
    .await;
    assert!(capped.contains("Stopped after 2 matching"), "{capped}");
    let one = run(
        "grep_files",
        json!({ "pattern": "needle", "path": "src/lib.rs" }),
    )
    .await;
    assert_eq!(one, "src/lib.rs:4: needle four\n");

    for (tool, path) in [
        ("glob", ".."),
        ("glob", "outdir"),
        ("glob", ".git"),
        ("grep_files", "../search-outside"),
        ("grep_files", "link.rs"),
        ("grep_files", "outdir/secret.rs"),
        ("grep_files", ".git/config"),
        ("grep_files", "bin.rs"),
    ] {
        let args = json!({ "pattern": "needle", "path": path });
        assert!(call(&ex, tool, args).await.is_err(), "{tool} {path}");
    }
    for pattern in ["../**/*.rs", "/etc/*"] {
        let args = json!({ "pattern": pattern });
        assert!(call(&ex, "glob", args).await.is_err(), "{pattern}");
    }
}

#[tokio::test]
async fn gitignore_applies_from_the_root_with_and_without_a_repository() {
    for repository in [false, true] {
        let root = temp_root(&format!("ignore-{repository}"));
        if repository {
            std::fs::create_dir(root.join(".git")).unwrap();
        }
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
        std::fs::write(root.join("src/a.log"), "needle\n").unwrap();
        std::fs::write(root.join("src/a.txt"), "needle\n").unwrap();
        let ex = executor(&[Group::Workspace], &ctx_with_root(&root)).unwrap();
        for path in [".", "src"] {
            let out = call(&ex, "glob", json!({ "pattern": "**/a.*", "path": path }))
                .await
                .unwrap();
            assert_eq!(out.content, "src/a.txt", "{repository} {path}");
            let out = call(
                &ex,
                "grep_files",
                json!({ "pattern": "needle", "path": path }),
            )
            .await
            .unwrap();
            assert_eq!(out.content, "src/a.txt:1: needle\n", "{repository} {path}");
        }
    }
}

/// A context whose commands run under the native OS sandbox, or `None` when it is unavailable.
async fn sandboxed_ctx(root: &Path) -> Option<BuiltinContext> {
    use oort_tools::oort_sandbox::{ActiveSandbox, SandboxHandle, SandboxSettings};
    let active = ActiveSandbox::resolve(SandboxSettings {
        auto_approve_offline: true,
        ..Default::default()
    })
    .await;
    if !active.enforcing() {
        eprintln!("native sandbox unavailable; skipping");
        return None;
    }
    Some(BuiltinContext {
        sandbox: SandboxHandle::new(active),
        ..ctx_with_root(root)
    })
}

#[tokio::test]
async fn sandboxed_run_command_confines_writes_and_reports_mode() {
    let root = temp_root("sbx-cmd");
    let Some(mut ctx) = sandboxed_ctx(&root).await else {
        return;
    };
    // Outside every writable root (the temp dir is writable inside the sandbox).
    let outside = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("sbx-outside-{}", std::process::id()));
    std::fs::create_dir_all(&outside).unwrap();
    let ex = executor(&[Group::Workspace], &ctx).unwrap();

    let ok = call(
        &ex,
        "run_command",
        json!({ "command": "echo hi > a.txt; cat a.txt" }),
    )
    .await
    .unwrap();
    assert!(!ok.is_error, "{}", ok.content);
    assert!(ok.content.starts_with("sandbox: "), "{}", ok.content);
    assert!(ok.content.contains("(offline)"));
    assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "hi\n");

    let denied = call(
        &ex,
        "run_command",
        json!({ "command": format!("touch {}/x", outside.display()) }),
    )
    .await
    .unwrap();
    assert!(denied.is_error);
    assert!(!outside.join("x").exists());
    assert!(
        denied.content.contains("[sandbox-blocked: filesystem]"),
        "{}",
        denied.content
    );

    // `sandbox: false` runs on the host.
    let host = call(
        &ex,
        "run_command",
        json!({ "command": format!("touch {}/y", outside.display()), "sandbox": false }),
    )
    .await
    .unwrap();
    assert!(!host.is_error, "{}", host.content);
    assert!(host.content.starts_with("sandbox: none (unsandboxed)"));
    assert!(outside.join("y").exists());

    // Approval preview describes the sandbox.
    let pv = preview("run_command", &json!({ "command": "ls" }), &ctx)
        .await
        .unwrap();
    assert_eq!(pv["sandbox"]["sandboxed"], true);
    assert_eq!(pv["sandbox"]["network"], "offline");
    let pv = preview(
        "run_command",
        &json!({ "command": "ls", "network": true }),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(pv["sandbox"]["network"], "network");

    // Timeouts still kill everything started inside the sandbox.
    ctx.commands.max_timeout = Duration::from_secs(1);
    let ex = executor(&[Group::Workspace], &ctx).unwrap();
    let started = Instant::now();
    let t = call(
        &ex,
        "run_command",
        json!({ "command": "(sleep 2; touch late) & wait" }),
    )
    .await
    .unwrap();
    assert!(
        t.is_error && t.content.contains("Timed out"),
        "{}",
        t.content
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        !root.join("late").exists(),
        "sandboxed child killed with the group"
    );
    let _ = std::fs::remove_dir_all(&outside);
}
