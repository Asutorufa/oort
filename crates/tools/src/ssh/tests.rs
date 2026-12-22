use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::*;
use crate::builtin::workspace::MAX_FILE_INDEX_BYTES;
use crate::workspace_backend::{TextEdit, WorkspaceBackend};

#[test]
fn quoting_survives_single_quotes() {
    assert_eq!(sh_quote("a'b"), r"'a'\''b'");
    assert_eq!(
        remote_sh("echo \"$1\"", &["it's"]),
        r#"sh -c 'echo "$1"' oort 'it'\''s'"#
    );
}

#[test]
fn target_validation_rejects_option_injection() {
    let mut t = SshTarget {
        id: "1".into(),
        name: "x".into(),
        host: "-oProxyCommand=evil".into(),
        port: None,
        username: None,
        identity_file: None,
        proxy_jump: None,
        strict_host_key: StrictHostKey::Yes,
    };
    assert!(t.validate().is_err());
    t.host = "gpu box".into();
    assert!(t.validate().is_err());
    t.host = "gpu-box".into();
    assert!(t.validate().is_ok());
    t.username = Some("-l".into());
    assert!(t.validate().is_err());
}

#[test]
fn interactive_args_force_a_tty_and_cd_into_the_root() {
    let t = SshTarget {
        id: "1".into(),
        name: "gpu".into(),
        host: "gpu-box".into(),
        port: Some(2222),
        username: None,
        identity_file: None,
        proxy_jump: None,
        strict_host_key: StrictHostKey::Yes,
    };
    let a = t.interactive_args("/srv/it's");
    assert!(a.iter().any(|i| i == "-tt") && !a.iter().any(|i| i == "-T"));
    assert!(a.iter().any(|x| x == "ControlMaster=auto"));
    let n = a.len();
    assert_eq!(a[n - 3], "--");
    assert_eq!(a[n - 2], "gpu-box");
    assert!(a[n - 1].starts_with(r"cd '/srv/it'\''s'"), "{}", a[n - 1]);
}

#[test]
fn relative_paths_are_confined_textually() {
    assert!(SshWorkspaceBackend::check_rel("../etc/passwd").is_err());
    assert!(SshWorkspaceBackend::check_rel("a/../../b").is_err());
    assert!(SshWorkspaceBackend::check_rel("/etc/passwd").is_err());
    assert_eq!(
        SshWorkspaceBackend::check_rel("./src/a.rs").unwrap(),
        "src/a.rs"
    );
    assert_eq!(SshWorkspaceBackend::check_rel("").unwrap(), ".");
}

#[test]
fn diagnoses_common_ssh_failures() {
    let mismatch = "@@@@@@@\n@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\n\
            The fingerprint for the ED25519 key sent by the remote host is\n\
            SHA256:4aM8cV1nZ7qW2eR9tY5uI0oP3sD6fG8h.\nHost key verification failed.\n";
    let d = SshDiagnosis::from_stderr(mismatch);
    assert_eq!(d.kind, "host_key_mismatch");
    assert_eq!(
        d.received_fingerprint.as_deref(),
        Some("SHA256:4aM8cV1nZ7qW2eR9tY5uI0oP3sD6fG8h")
    );
    assert_eq!(
        SshDiagnosis::from_stderr("ci@x: Permission denied (publickey).\n").kind,
        "auth_failed"
    );
    assert_eq!(
        SshDiagnosis::from_stderr(
            "ssh: Could not resolve hostname nope: Name or service not known\n"
        )
        .kind,
        "unreachable"
    );
    assert_eq!(
            SshDiagnosis::from_stderr(
                "No ED25519 host key is known for nas.lan and you have requested strict checking.\nHost key verification failed.\n"
            )
            .kind,
            "host_key_unknown"
        );
}

#[test]
fn parses_ssh_config_hosts() {
    let cfg = "Host *\n  ServerAliveInterval 30\n\nHost gpu-box gpu\n  HostName 10.24.8.14\n  User ubuntu\n  Port 2222\n  ProxyJump bastion.corp\n  IdentityFile ~/.ssh/id_gpu\n\nHost *.internal !bad\nMatch host foo\n  User nobody\nHost=nas\n  Hostname=nas.lan\n";
    let hosts = parse_ssh_config(cfg);
    let names: Vec<&str> = hosts.iter().map(|h| h.alias.as_str()).collect();
    assert_eq!(names, ["gpu-box", "gpu", "nas"]);
    assert_eq!(hosts[0].hostname.as_deref(), Some("10.24.8.14"));
    assert_eq!(hosts[0].port, Some(2222));
    assert_eq!(hosts[0].proxy_jump.as_deref(), Some("bastion.corp"));
    assert_eq!(hosts[1].user.as_deref(), Some("ubuntu"));
    assert_eq!(hosts[2].hostname.as_deref(), Some("nas.lan"));
}

#[test]
fn converts_search_output() {
    let m = r#"{"type":"match","data":{"path":{"text":"./src/a.rs"},"lines":{"text":"fn main() {\n"},"line_number":3}}"#;
    assert_eq!(
        rg_json_line(m, Some("gpu")),
        Some((true, "gpu/src/a.rs:3: fn main() {\n".into()))
    );
    let c = r#"{"type":"context","data":{"path":{"text":"b.rs"},"lines":{"text":"x\n"},"line_number":2}}"#;
    assert_eq!(rg_json_line(c, None), Some((false, "b.rs-2- x\n".into())));
    assert_eq!(
        grep_line("./src/my-file.rs:12:let a = 1;", None),
        Some((true, "src/my-file.rs:12: let a = 1;\n".into()))
    );
    assert_eq!(
        grep_line("src/x.rs-11-ctx", None),
        Some((false, "src/x.rs-11- ctx\n".into()))
    );
}

#[test]
fn remote_paths() {
    assert_eq!(remote_parent("/srv/train"), Some("/srv".into()));
    assert_eq!(remote_parent("/srv"), Some("/".into()));
    assert_eq!(remote_parent("/"), None);
    assert_eq!(remote_join("/", "srv"), "/srv");
}

/// Runs a remote script through a local `sh`, as the remote login shell would.
fn run_local(body: &str, args: &[&str], stdin: Option<&str>) -> std::process::Output {
    use std::io::Write;
    let mut child = std::process::Command::new("sh")
        .arg("-c")
        .arg(remote_sh(body, args))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    if let Some(s) = stdin {
        pipe.write_all(s.as_bytes()).unwrap();
    }
    drop(pipe);
    child.wait_with_output().unwrap()
}

fn die_msg(out: &std::process::Output) -> String {
    assert_eq!(out.status.code(), Some(DIE), "{out:?}");
    String::from_utf8_lossy(&out.stderr).trim().to_string()
}

#[cfg(unix)]
#[test]
fn remote_scripts_confine_and_roundtrip_locally() {
    let dir = std::env::temp_dir().join(format!("oort-ssh-sh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub/.git")).unwrap();
    std::fs::write(dir.join("sub/a.txt"), "hello\nit's\n").unwrap();
    std::os::unix::fs::symlink("/etc", dir.join("escape")).unwrap();
    let root = dir.display().to_string();
    let max = MAX_FILE_INDEX_BYTES.to_string();

    let out = run_local(&script(READ), &[&root, "sub/a.txt", &max], None);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "11\nhello\nit's\n");

    for bad in ["escape/passwd", "escape", "../x"] {
        let out = run_local(&script(READ), &[&root, bad, &max], None);
        assert!(die_msg(&out).contains("outside the workspace"), "{bad}");
    }
    let out = run_local(&script(READ), &[&root, "missing.txt", &max], None);
    assert!(die_msg(&out).contains("No such file"));

    // Writes create parents atomically; writes through a symlinked dir are refused.
    let out = run_local(&script(WRITE), &[&root, "new/deep/b.txt"], Some("x'y\n"));
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        std::fs::read_to_string(dir.join("new/deep/b.txt")).unwrap(),
        "x'y\n"
    );
    let out = run_local(&script(WRITE), &[&root, "escape/oort-x"], Some("x"));
    assert!(die_msg(&out).contains("outside the workspace"));
    let out = run_local(&script(WRITE), &[&root, "escape"], Some("x"));
    assert!(die_msg(&out).contains("outside the workspace"));

    let out = run_local(&script(READ_FOR_WRITE), &[&root, "nope.txt", &max], None);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "N\n");
    let out = run_local(&script(READ_FOR_WRITE), &[&root, "sub/a.txt", &max], None);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "E\nhello\nit's\n");

    let out = run_local(&script(FILES), &[&root, ".", "100"], None);
    assert!(out.status.success(), "{out:?}");
    let mut files: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.strip_prefix("./").unwrap_or(l).to_string())
        .collect();
    files.sort();
    assert_eq!(files, ["new/deep/b.txt", "sub/a.txt"]);

    let out = run_local(LIST_DIRS, &[&root], None);
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[1], "ok");
    assert!(lines.contains(&"0 new"));
    assert!(lines.contains(&"1 sub"));
    let out = run_local(LIST_DIRS, &[&format!("{root}/nope")], None);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).lines().nth(1),
        Some("missing")
    );

    // Commands run in the confined cwd with their exit status.
    let out = run_local(
        &script(RUN),
        &[&root, "sub", "tok1", "pwd; echo err >&2; exit 3"],
        None,
    );
    assert_eq!(out.status.code(), Some(3));
    assert!(
        String::from_utf8_lossy(&out.stdout)
            .trim_end()
            .ends_with("/sub")
    );
    let out = run_local(&script(RUN), &[&root, "escape", "tok2", "true"], None);
    assert!(die_msg(&out).contains("outside the workspace"));

    let out = run_local(GIT, &[&root, "--version"], None);
    assert!(out.status.success());

    // Search via grep (always present) and rg (when installed).
    let out = run_local(
        &script(GREP),
        &[
            &root,
            ".",
            "grep",
            "-rnHI",
            "--exclude-dir=.git",
            "-C",
            "0",
            "-E",
            "-e",
            "it.s",
            "--",
            ".",
        ],
        None,
    );
    let hits: Vec<_> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| grep_line(l, None))
        .collect();
    assert_eq!(hits, [(true, "sub/a.txt:2: it's\n".to_string())]);
    if std::process::Command::new("rg")
        .arg("--version")
        .output()
        .is_ok()
    {
        let out = run_local(
            &script(GREP),
            &[
                &root, ".", "rg", "--json", "--hidden", "-s", "-e", "hel+o", "--", ".",
            ],
            None,
        );
        let hits: Vec<_> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| rg_json_line(l, Some("gpu")))
            .collect();
        assert_eq!(hits, [(true, "gpu/sub/a.txt:1: hello\n".to_string())]);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn streaming_transfer_scripts_are_uncapped_and_atomic() {
    let dir = std::env::temp_dir().join(format!("oort-ssh-xfer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink("/etc", dir.join("escape")).unwrap();
    let root = dir.display().to_string();
    // Larger than MAX_FILE_INDEX_BYTES, which used to truncate downloads.
    let big: String = "0123456789abcdef".repeat(MAX_FILE_INDEX_BYTES as usize / 16 + 4096);
    let size = big.len().to_string();

    let out = run_local(&script(UPLOAD), &[&root, "d/big.bin", &size], Some(&big));
    assert!(out.status.success(), "{out:?}");
    assert_eq!(std::fs::read_to_string(dir.join("d/big.bin")).unwrap(), big);

    let out = run_local(&script(DOWNLOAD), &[&root, "d/big.bin"], None);
    assert!(out.status.success(), "{out:?}");
    let nl = out.stdout.iter().position(|b| *b == b'\n').unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout[..nl]), size);
    assert_eq!(&out.stdout[nl + 1..], big.as_bytes());

    // A short (interrupted) upload keeps the old file and removes its temp file.
    let out = run_local(
        &script(UPLOAD),
        &[&root, "d/big.bin", &size],
        Some("partial"),
    );
    assert!(die_msg(&out).contains("upload incomplete"), "{out:?}");
    assert_eq!(std::fs::read_to_string(dir.join("d/big.bin")).unwrap(), big);
    let names: Vec<_> = std::fs::read_dir(dir.join("d"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, [std::ffi::OsString::from("big.bin")]);

    // `new` keeps an existing file and still creates others.
    let out = run_local(
        &script(UPLOAD),
        &[&root, "d/big.bin", "1", "new"],
        Some("x"),
    );
    assert!(die_msg(&out).contains("already exists"), "{out:?}");
    assert_eq!(std::fs::read_to_string(dir.join("d/big.bin")).unwrap(), big);
    let out = run_local(
        &script(UPLOAD),
        &[&root, "e/new.bin", "1", "new"],
        Some("x"),
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(std::fs::read_to_string(dir.join("e/new.bin")).unwrap(), "x");

    for bad in ["escape/oort-x", "escape", "../x"] {
        let out = run_local(&script(UPLOAD), &[&root, bad, "1"], Some("x"));
        assert!(die_msg(&out).contains("outside the workspace"), "{bad}");
    }
    for bad in ["escape/passwd", "escape", "../x"] {
        let out = run_local(&script(DOWNLOAD), &[&root, bad], None);
        assert!(die_msg(&out).contains("outside the workspace"), "{bad}");
    }
    let out = run_local(&script(DOWNLOAD), &[&root, "d"], None);
    assert!(die_msg(&out).contains("not a regular file"));
    let out = run_local(&script(UPLOAD), &[&root, "d", "1"], Some("x"));
    assert!(die_msg(&out).contains("is a directory"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn remote_kill_stops_the_whole_process_group() {
    let dir = std::env::temp_dir().join(format!("oort-ssh-kill-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let root = dir.display().to_string();
    let token = format!("t{}", std::process::id());
    let marker = dir.join("survived");
    let cmd = format!("(sleep 3; touch {}) & sleep 30", marker.display());
    let mut child = std::process::Command::new("sh")
        .arg("-c")
        .arg(remote_sh(&script(RUN), &[&root, ".", &token, &cmd]))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let out = run_local(KILL, &[&token], None);
    assert!(out.status.success());
    let status = child.wait().unwrap();
    assert!(!status.success());
    std::thread::sleep(Duration::from_secs(4));
    assert!(!marker.exists(), "a grandchild outlived the kill");
    let _ = std::fs::remove_dir_all(&dir);
}

/// End-to-end against `ssh localhost` when `OORT_SSH_TEST_HOST` is set (skipped otherwise).
#[tokio::test]
async fn live_roundtrip_when_configured() {
    let Ok(host) = std::env::var("OORT_SSH_TEST_HOST") else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("oort-ssh-live-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("sub/a.txt"), "hello\nworld\n").unwrap();
    let target = Arc::new(SshTarget {
        id: "t".into(),
        name: "live".into(),
        host,
        port: None,
        username: None,
        identity_file: None,
        proxy_jump: None,
        strict_host_key: StrictHostKey::AcceptNew,
    });
    let b = SshWorkspaceBackend::new(target.clone(), dir.display().to_string(), false);
    let read = b.read_file("sub/a.txt", 1, 10, 10_000).await.unwrap();
    assert!(read.contains("world"), "{read}");
    assert!(b.read_file("../etc/passwd", 1, 1, 100).await.is_err());
    b.write_file("new/b.txt", Some("x\n"), None, None, false)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("new/b.txt")).unwrap(),
        "x\n"
    );
    let edit = |old_text, new_text| TextEdit {
        old_text,
        new_text,
        replace_all: false,
    };
    b.edit_file("new/b.txt", &[edit("x", "z"), edit("z", "y")])
        .await
        .unwrap();
    assert!(
        b.edit_file("new/b.txt", &[edit("y", "w"), edit("nope", "w")])
            .await
            .is_err()
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("new/b.txt")).unwrap(),
        "y\n"
    );
    let files = b
        .glob("**/*.txt", None, None, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(files, ["new/b.txt", "sub/a.txt"]);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc", dir.join("escape")).unwrap();
        assert!(b.read_file("escape/passwd", 1, 1, 100).await.is_err());
        assert!(
            b.write_file("escape/x", Some("x"), None, None, false)
                .await
                .is_err()
        );
    }
    // Any bytes arrive as they are, and an existing file is kept unless told otherwise.
    let bytes: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 256) as u8).collect();
    let size = bytes.len() as u64;
    for (overwrite, ok) in [(false, true), (false, false), (true, true)] {
        let saved = b
            .write_stream("in/a b.tar.gz", size, &mut bytes.as_slice(), overwrite)
            .await;
        assert_eq!(saved.is_ok(), ok, "{saved:?}");
        assert!(std::fs::read(dir.join("in/a b.tar.gz")).unwrap() == bytes);
    }
    let ro = SshWorkspaceBackend::new(target.clone(), dir.display().to_string(), true);
    assert!(
        ro.write_stream("d.bin", 1, &mut &b"x"[..], true)
            .await
            .is_err()
    );
    assert!(
        ro.write_file("c.txt", Some("x"), None, None, false)
            .await
            .is_err()
    );
    let listing = list_dirs(&target, &dir.display().to_string(), false, "", 200)
        .await
        .unwrap();
    assert!(listing.entries.iter().any(|e| e.name == "sub"));
    let report = probe(&target, Some(&dir.display().to_string())).await;
    assert!(report.ok, "{report:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
