//! Real OS enforcement (skipped when the native driver is unavailable on this host).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use oort_sandbox::{
    CommandSpec, DriverKind, NetworkMode, SandboxDriver, SandboxPolicy, SandboxSettings,
    make_driver,
};

struct Fixture {
    base: PathBuf,
    work: PathBuf,
    outside: PathBuf,
    secret: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("oort-sbx-it-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let work = base.join("work");
        let outside = base.join("outside");
        let secret = base.join("home/.ssh");
        for d in [&work.join(".git/hooks"), &outside, &secret] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(secret.join("id_ed25519"), "PRIVATE").unwrap();
        Self {
            base,
            work,
            outside,
            secret,
        }
    }

    fn policy(&self, network: NetworkMode) -> SandboxPolicy {
        SandboxPolicy {
            writable_roots: vec![self.work.clone()],
            read_only_roots: vec![],
            deny_read: vec![self.secret.clone()],
            deny_write: vec![self.work.join(".git/hooks")],
            network,
            allow_local_binding: true,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

async fn native() -> Option<std::sync::Arc<dyn SandboxDriver>> {
    let d = make_driver(DriverKind::native(), &SandboxSettings::default());
    if d.id() == "none" || !d.probe().await.is_available() {
        eprintln!("native sandbox unavailable; skipping");
        return None;
    }
    Some(d)
}

async fn run(
    d: &dyn SandboxDriver,
    policy: &SandboxPolicy,
    cwd: &Path,
    cmd: &str,
) -> (bool, String) {
    let w = d.wrap(&CommandSpec::shell(cmd, cwd), policy).unwrap();
    let out = w
        .spec
        .to_tokio()
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

#[tokio::test]
async fn confines_filesystem() {
    let Some(d) = native().await else { return };
    let f = Fixture::new("fs");
    let p = f.policy(NetworkMode::Disabled);

    let (ok, out) = run(&*d, &p, &f.work, "echo hi > a.txt && cat a.txt").await;
    assert!(ok, "{out}");
    assert_eq!(
        std::fs::read_to_string(f.work.join("a.txt")).unwrap(),
        "hi\n"
    );

    let (ok, _) = run(
        &*d,
        &p,
        &f.work,
        &format!("touch {}/x", f.outside.display()),
    )
    .await;
    assert!(!ok, "write outside the workspace must fail");
    assert!(!f.outside.join("x").exists());

    let (ok, out) = run(
        &*d,
        &p,
        &f.work,
        &format!("cat {}/id_ed25519", f.secret.display()),
    )
    .await;
    assert!(!ok && !out.contains("PRIVATE"), "secret leaked: {out}");

    let (ok, _) = run(&*d, &p, &f.work, "touch .git/hooks/pre-commit").await;
    assert!(!ok, "deny_write must hold inside a writable root");
}

#[tokio::test]
async fn disables_network() {
    let Some(d) = native().await else { return };
    if d.id() != "bwrap" {
        return;
    }
    let f = Fixture::new("net");
    // In a fresh network namespace only `lo` exists.
    let count = "grep -c : /proc/net/dev";
    let (_, offline) = run(&*d, &f.policy(NetworkMode::Disabled), &f.work, count).await;
    assert_eq!(offline.trim(), "1", "offline: {offline}");
}

#[cfg(unix)]
#[tokio::test]
async fn process_group_kill_stops_wrapped_command() {
    let Some(d) = native().await else { return };
    let f = Fixture::new("kill");
    let w = d
        .wrap(
            &CommandSpec::shell("sleep 30", &f.work),
            &f.policy(NetworkMode::Disabled),
        )
        .unwrap();
    let mut cmd = w.spec.to_tokio();
    cmd.stdin(Stdio::null()).process_group(0).kill_on_drop(true);
    let mut child = cmd.spawn().unwrap();
    let pid = child.id().unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let started = Instant::now();
    // SAFETY: plain syscall on the group created for this child.
    unsafe {
        libc::killpg(pid as libc::pid_t, libc::SIGKILL);
    }
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait())
        .await
        .expect("child must exit after killpg");
    assert!(started.elapsed() < Duration::from_secs(5));
}
