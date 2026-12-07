use axum::http::HeaderMap;

use super::*;
use oort_tools::CommandOrigin;

#[test]
fn plain_text_drops_escapes_and_applies_overwrites() {
    let raw =
        b"\x1b[1;32mok\x1b[0m done\r\nprogress 10%\rprogress 100%\n\x1b]0;title\x07$ lsx\x08\n";
    assert_eq!(plain_text(raw), "ok done\nprogress 100%\n$ ls\n");
}

#[test]
fn origin_must_match_host_or_public_url() {
    let mut h = HeaderMap::new();
    h.insert("host", "127.0.0.1:3000".parse().unwrap());
    assert!(origin_allowed("http://127.0.0.1:3000", &h, None));
    assert!(!origin_allowed("http://evil.example", &h, None));
    assert!(!origin_allowed("http://127.0.0.1:4000", &h, None));
    assert!(origin_allowed(
        "https://oort.example",
        &h,
        Some("https://oort.example/")
    ));
    assert!(!origin_allowed("null", &h, None));
}

#[tokio::test]
async fn local_terminal_echoes_and_exits() {
    if !cfg!(unix) {
        return;
    }
    let mgr = Arc::new(TerminalManager::default());
    let dir = std::env::temp_dir();
    let t = mgr
        .open(OpenRequest {
            session_id: "s1".into(),
            root: String::new(),
            target: TerminalTarget::Local { dir },
            cols: 80,
            rows: 24,
        })
        .expect("open");
    assert_eq!(mgr.list(Some("s1")).len(), 1);
    assert_eq!(t.info().origin, "shell");
    assert!(!t.info().interactive_lock);
    t.write(b"echo oort-$((40+2))\nexit 3\n").unwrap();
    tokio::time::timeout(Duration::from_secs(10), t.done.cancelled())
        .await
        .expect("shell exits");
    let mut text = String::new();
    for _ in 0..50 {
        text = plain_text(&t.scrollback());
        if text.contains("oort-42") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(text.contains("oort-42"), "{text}");
    assert_eq!(t.info().exit_code, Some(3));
    mgr.sweep(IDLE_TIMEOUT);
    assert!(mgr.list(None).is_empty());
}

#[tokio::test]
async fn command_pty_normalizes_output_and_defaults_locked() {
    if !cfg!(unix) {
        return;
    }
    let mgr = Arc::new(TerminalManager::default());
    let t = mgr
        .spawn_command(CommandPtySpec {
            session_id: "s-cmd".into(),
            root: String::new(),
            tool_call_id: Some("call_1".into()),
            command_display: "printf progress".into(),
            program: "sh".into(),
            args: vec![
                "-c".into(),
                "printf '\\033[32mhi\\033[0m\\r\\n10%%\\r100%%\\n'".into(),
            ],
            cwd: std::env::temp_dir(),
            env: vec![],
            cols: 120,
            rows: 36,
            sandbox_driver: Some("bwrap".into()),
            output_byte_limit: None,
            origin: CommandOrigin::Command,
        })
        .expect("spawn_command");
    let info = t.info();
    assert_eq!(info.origin, "command");
    assert!(info.interactive_lock);
    assert_eq!(info.tool_call_id.as_deref(), Some("call_1"));
    assert_eq!(info.sandbox_driver.as_deref(), Some("bwrap"));

    let exit = tokio::time::timeout(Duration::from_secs(10), mgr.wait_for_exit(&t.id))
        .await
        .expect("wait")
        .expect("status");
    assert_eq!(exit.exit_code, Some(0));
    assert!(!exit.aborted_by_user);

    // Give reader thread a moment to flush trailing bytes.
    let mut out = String::new();
    for _ in 0..30 {
        let (text, _, _) = mgr.output(&t.id, None).unwrap();
        out = text;
        if out.contains("100%") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(out.contains("hi"), "got: {out:?}");
    assert!(out.contains("100%"), "got: {out:?}");
    assert!(!out.contains("\x1b["), "ANSI not stripped: {out:?}");
}

#[tokio::test]
async fn command_pty_takeover_accepts_stdin_and_kill_aborts_gracefully() {
    if !cfg!(unix) {
        return;
    }
    let mgr = Arc::new(TerminalManager::default());
    // Interactive command waiting for stdin line.
    let t = mgr
        .spawn_command(CommandPtySpec {
            session_id: "s-takeover".into(),
            root: String::new(),
            tool_call_id: None,
            command_display: "read ans".into(),
            program: "sh".into(),
            args: vec![
                "-c".into(),
                "printf 'prompt: '; read ans; printf 'got=%s\\n' \"$ans\"".into(),
            ],
            cwd: std::env::temp_dir(),
            env: vec![],
            cols: 80,
            rows: 24,
            sandbox_driver: None,
            output_byte_limit: None,
            origin: CommandOrigin::Acp,
        })
        .expect("spawn");
    assert!(t.is_locked());
    let unlocked = mgr.set_interactive_lock(&t.id, Some(false)).unwrap();
    assert!(!unlocked.interactive_lock);
    t.write(b"yes\n").unwrap();
    let exit = tokio::time::timeout(Duration::from_secs(10), mgr.wait_for_exit(&t.id))
        .await
        .expect("wait")
        .expect("status");
    assert_eq!(exit.exit_code, Some(0));
    let mut out = String::new();
    for _ in 0..30 {
        out = mgr.output(&t.id, None).unwrap().0;
        if out.contains("got=yes") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(out.contains("got=yes"), "got: {out:?}");

    // Now test per-command kill by user.
    let t2 = mgr
        .spawn_command(CommandPtySpec {
            session_id: "s-takeover".into(),
            root: String::new(),
            tool_call_id: None,
            command_display: "sleep 30".into(),
            program: "sh".into(),
            args: vec!["-c".into(), "echo started; sleep 30".into()],
            cwd: std::env::temp_dir(),
            env: vec![],
            cols: 80,
            rows: 24,
            sandbox_driver: None,
            output_byte_limit: None,
            origin: CommandOrigin::Command,
        })
        .expect("spawn sleep");
    tokio::time::sleep(Duration::from_millis(120)).await;
    let killed = mgr.kill_command(&t2.id, true).unwrap();
    assert!(killed.aborted_by_user);
    let exit2 = tokio::time::timeout(Duration::from_secs(10), mgr.wait_for_exit(&t2.id))
        .await
        .expect("killed exits")
        .expect("status");
    assert!(exit2.aborted_by_user);
}
