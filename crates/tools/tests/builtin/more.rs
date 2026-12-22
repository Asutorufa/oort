use std::path::{Path, PathBuf};

use oort_agent::ToolExecutor;
use oort_tools::BuiltinContext;
use serde_json::{Value, json};

use super::*;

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
    let edit = |path: &str, old: &str, new: &str| json!({ "path": path, "edits": [{ "old_text": old, "new_text": new }] });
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
    all["edits"][0]["replace_all"] = json!(true);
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

#[tokio::test]
async fn view_image_reads_urls_and_workspace_files() {
    let base = web_server().await;
    let root = temp_root("view_image");
    std::fs::write(root.join("dot.png"), PIXEL_PNG).unwrap();
    std::fs::write(root.join("fake.png"), b"not a picture").unwrap();
    let ex = executor(&[Group::Utilities, Group::Workspace], &ctx_with_root(&root)).unwrap();

    let web = call(&ex, "view_image", json!({ "url": format!("{base}/pixel") }))
        .await
        .unwrap();
    assert_eq!(web.images.len(), 1);
    let local = call(&ex, "view_image", json!({ "path": "dot.png" }))
        .await
        .unwrap();
    assert!(local.content.contains("image/png"), "{}", local.content);
    assert_eq!(local.images.len(), 1);
    // read_file hands a picture over the same way.
    let read = call(&ex, "read_file", json!({ "path": "dot.png" }))
        .await
        .unwrap();
    assert_eq!(read.images.len(), 1);

    for (args, why) in [
        (json!({ "path": "fake.png" }), "not a PNG"),
        (json!({ "path": "../outside.png" }), "outside"),
        (json!({}), "exactly one"),
        (
            json!({ "path": "dot.png", "url": format!("{base}/pixel") }),
            "exactly one",
        ),
        (json!({ "url": "file:///etc/x.png" }), "only http"),
    ] {
        let err = call(&ex, "view_image", args.clone()).await.unwrap_err();
        assert!(err.contains(why), "{args}: {err}");
    }
}

#[tokio::test]
async fn edit_file_applies_several_edits_together_or_not_at_all() {
    const TEXT: &str = "one\n1\n2\n3\n4\n5\n6\n7\n8\ntwo\nx\nx\n";
    let root = temp_root("multi-edit");
    let docs = temp_root("multi-edit-docs");
    let locked = temp_root("multi-edit-locked");
    for dir in [&root, &docs, &locked] {
        std::fs::write(dir.join("a.txt"), TEXT).unwrap();
    }
    let named = |alias: &str, dir: &std::path::Path, primary, read_only| oort_tools::NamedRoot {
        alias: alias.into(),
        backend: Arc::new(oort_tools::LocalWorkspaceBackend::new(
            dir.to_path_buf(),
            read_only,
        )),
        is_primary: primary,
        read_only,
    };
    let mut ctx = ctx_with_root(&root);
    ctx.workspace = Some(Arc::new(oort_tools::WorkspaceSet::from_roots(vec![
        named("app", &root, true, false),
        named("docs", &docs, false, false),
        named("locked", &locked, false, true),
    ])));
    let ex = executor(&[Group::Workspace], &ctx).unwrap();
    let read = |dir: &std::path::Path| std::fs::read_to_string(dir.join("a.txt")).unwrap();
    let good = json!([
        { "old_text": "one", "new_text": "ONE" },
        { "old_text": "two", "new_text": "TWO" },
        { "old_text": "x", "new_text": "y", "replace_all": true },
    ]);

    // One bad edit, or malformed arguments, change nothing.
    for (args, expected) in [
        (
            json!({ "edits": [
                { "old_text": "one", "new_text": "ONE" },
                { "old_text": "nope", "new_text": "w" },
                { "old_text": "x", "new_text": "y" },
            ] }),
            &["edit 2: old_text not found", "edit 3: old_text occurs 2"][..],
        ),
        (
            json!({ "edits": [
                { "old_text": "one", "new_text": "ONE" },
                { "old_text": "ONE", "new_text": "one" },
            ] }),
            &["unchanged"],
        ),
        (
            json!({ "edits": [{ "old_text": "one" }] }),
            &["edit 1: missing string argument `new_text`"],
        ),
        (json!({ "edits": [] }), &["must not be empty"]),
        (json!({ "edits": "one" }), &["pass `edits`"]),
        (
            json!({ "old_text": "one", "new_text": "1" }),
            &["pass `edits`"],
        ),
    ] {
        let mut args = args;
        args["path"] = json!("a.txt");
        let pv = preview("edit_file", &args, &ctx).await.unwrap();
        assert_eq!(pv["kind"], "error", "{args}");
        let e = call(&ex, "edit_file", args).await.unwrap_err();
        for part in expected {
            assert!(e.contains(part), "{part}: {e}");
            assert!(pv["error"].as_str().unwrap().contains(part), "{pv}");
        }
        assert_eq!(read(&root), TEXT);
    }

    // The preview is one diff with a hunk for each separate place.
    let args = json!({ "path": "docs/a.txt", "edits": good });
    let pv = preview("edit_file", &args, &ctx).await.unwrap();
    assert_eq!(pv["kind"], "diff");
    let diff = pv["diff"].as_str().unwrap();
    assert_eq!(diff.matches("\n@@ ").count(), 2, "{diff}");
    assert_eq!(diff.matches("+++ ").count(), 1, "{diff}");
    assert!(diff.contains("+ONE") && diff.contains("+TWO"), "{diff}");
    assert_eq!(read(&docs), TEXT);

    let out = call(&ex, "edit_file", args).await.unwrap();
    assert!(out.content.contains("(+4 −4)"), "{}", out.content);
    assert_eq!(read(&docs), "ONE\n1\n2\n3\n4\n5\n6\n7\n8\nTWO\ny\ny\n");
    assert_eq!(read(&root), TEXT);

    // Later edits see earlier ones; `root` picks the root as a prefix does.
    let args = json!({ "path": "a.txt", "root": "app", "edits": [
        { "old_text": "one", "new_text": "first" },
        { "old_text": "first\n1", "new_text": "first" },
    ] });
    call(&ex, "edit_file", args).await.unwrap();
    assert!(read(&root).starts_with("first\n2\n"));

    let args = json!({ "path": "locked/a.txt", "edits": good });
    let e = call(&ex, "edit_file", args).await.unwrap_err();
    assert!(e.contains("read-only"), "{e}");
    assert_eq!(read(&locked), TEXT);
}
