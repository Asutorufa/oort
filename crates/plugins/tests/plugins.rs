//! Loading, writing and running real plugin directories.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use oort_plugins::{
    ContextScope, FileStatus, HookAction, HookRunner, RunError, confined, diff_files, load,
    run_once, scan, write_files,
};
use serde_json::json;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        let d = std::env::temp_dir().join(format!("oort-plugins-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn manifest(id: &str, rest: &str) -> String {
    format!("[plugin]\nid = \"{id}\"\nname = \"Kit\"\nversion = \"0.1.0\"\n{rest}")
}

fn files(list: &[(&str, &str)]) -> BTreeMap<String, String> {
    list.iter()
        .map(|(p, t)| (p.to_string(), t.to_string()))
        .collect()
}

fn hook(command: &str, extra: &str) -> String {
    manifest(
        "kit",
        &format!("[[hooks]]\nevents = [\"*\"]\ncommand = \"{command}\"\n{extra}"),
    )
}

#[test]
fn writes_are_confined_and_all_or_nothing() {
    let root = Dir::new();
    let toml = manifest(
        "kit",
        "[[ui_renderers]]\ntool = \"t\"\nentry = \"ui/a.html\"\n",
    );
    let good = files(&[("oort-plugin.toml", &toml), ("ui/a.html", "<p>")]);
    write_files(&root.0, "kit", &good, true).unwrap();
    assert!(!root.0.join("kit").exists(), "a dry run writes nothing");
    write_files(&root.0, "kit", &good, false).unwrap();

    let outside = root.0.join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, root.0.join("kit/link")).unwrap();
    for bad in [
        "../x",
        "/etc/x",
        "a/../../x",
        "link/x",
        ".git/hooks/post-merge",
        "",
    ] {
        assert!(
            write_files(&root.0, "kit", &files(&[(bad, "x")]), false).is_err(),
            "{bad}"
        );
    }
    assert!(write_files(&root.0, "../kit", &good, false).is_err());
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);

    // An invalid manifest leaves the plugin as it was.
    let broken = files(&[("oort-plugin.toml", "nope"), ("ui/a.html", "new")]);
    assert!(write_files(&root.0, "kit", &broken, false).is_err());
    assert_eq!(
        std::fs::read_to_string(root.0.join("kit/ui/a.html")).unwrap(),
        "<p>"
    );

    let changes = diff_files(
        &root.0,
        "kit",
        &files(&[
            ("ui/a.html", "<b>"),
            ("ui/b.html", ""),
            ("oort-plugin.toml", &toml),
        ]),
    )
    .unwrap();
    let status: Vec<_> = changes.iter().map(|c| c.status).collect();
    assert_eq!(
        status,
        [
            FileStatus::Unchanged,
            FileStatus::Modified,
            FileStatus::Added
        ]
    );
    // Nothing is left behind.
    let hidden = std::fs::read_dir(&root.0)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with('.'))
        .count();
    assert_eq!(hidden, 0);
}

#[test]
fn scanning_reports_broken_plugins() {
    let root = Dir::new();
    let dir = |name: &str, toml: &str| {
        std::fs::create_dir(root.0.join(name)).unwrap();
        std::fs::write(root.0.join(name).join("oort-plugin.toml"), toml).unwrap();
    };
    dir("kit", &manifest("kit", ""));
    dir("renamed", &manifest("other", ""));
    dir(
        "missing",
        &manifest(
            "missing",
            "[[ui_renderers]]\ntool=\"t\"\nentry=\"no.html\"\n",
        ),
    );
    dir(
        "no-scene",
        &manifest(
            "no-scene",
            "[[chat_scenes]]\nid=\"s\"\nname=\"S\"\nentry=\"../kit/s.html\"\n",
        ),
    );
    std::fs::create_dir(root.0.join("not-a-plugin")).unwrap();
    let (good, broken) = scan(&root.0, &[]);
    assert_eq!(good.iter().map(|p| p.id()).collect::<Vec<_>>(), ["kit"]);
    let ids: Vec<_> = broken.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(ids, ["missing", "no-scene", "renamed"]);

    std::os::unix::fs::symlink("/etc/hostname", root.0.join("kit/leak")).unwrap();
    assert!(confined(&root.0.join("kit"), "leak").is_err());
}

async fn ask(root: &Path, toml: &str, script: &str) -> Result<HookAction, RunError> {
    let plugin = write_files(
        root,
        "kit",
        &files(&[("oort-plugin.toml", toml), ("h.sh", script)]),
        false,
    )
    .unwrap();
    HookRunner::default()
        .call(&plugin, &plugin.manifest.hooks[0], json!({"tool": "x"}))
        .await
}

#[tokio::test]
async fn oneshot_hooks_answer_fail_and_time_out() {
    let root = Dir::new();
    let toml = hook("sh h.sh", "timeout_ms = 2000");
    let answer = ask(
        &root.0,
        &toml,
        "read l; echo \"{\\\"action\\\":\\\"block\\\",\\\"reason\\\":\\\"$OORT_PLUGIN_ID\\\"}\"",
    )
    .await;
    assert_eq!(
        answer,
        Ok(HookAction::Block {
            reason: "kit".into()
        })
    );
    assert_eq!(ask(&root.0, &toml, "true").await, Ok(HookAction::Allow));
    let e = ask(&root.0, &toml, "echo oops >&2; exit 3")
        .await
        .unwrap_err();
    assert!(e.to_string().contains("oops"), "{e}");
    assert!(matches!(
        ask(&root.0, &toml, "echo nope").await,
        Err(RunError::BadAnswer(_))
    ));
    assert!(matches!(
        ask(&root.0, &toml, "echo '{\"action\":\"blok\"}'").await,
        Err(RunError::BadAnswer(_))
    ));
    // The whole process group goes with the hook.
    let started = std::time::Instant::now();
    let toml = hook("sh h.sh", "timeout_ms = 200");
    assert_eq!(
        ask(&root.0, &toml, "sleep 30 | cat").await,
        Err(RunError::Timeout(200))
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn persistent_hooks_share_one_process_and_come_back() {
    let root = Dir::new();
    let toml = hook("sh h.sh", "mode = \"persistent\"\ntimeout_ms = 3000");
    // Answers with its pid; `die` ends it.
    let script = r#"while read -r l; do
case "$l" in *die*) exit 1;; esac
id=$(echo "$l" | sed 's/.*"id":"\([^"]*\)".*/\1/')
echo "noise"
echo "{\"id\":\"$id\",\"action\":\"append\",\"text\":\"$$\"}"
done"#;
    let plugin = write_files(
        &root.0,
        "kit",
        &files(&[("oort-plugin.toml", &toml), ("h.sh", script)]),
        false,
    )
    .unwrap();
    let runner = HookRunner::default();
    let h = &plugin.manifest.hooks[0];
    let call = |tool: &str| runner.call(&plugin, h, json!({ "tool": tool }));
    let (a, b) = tokio::join!(call("a"), call("b"));
    let first = a.unwrap();
    assert_eq!(first, b.unwrap());
    assert!(matches!(call("die").await, Err(RunError::Exit { .. })));
    assert!(matches!(call("c").await, Err(RunError::BackingOff(_))));
    tokio::time::sleep(Duration::from_millis(350)).await;
    let again = call("c").await.unwrap();
    assert_ne!(again, first, "a new process");
    runner.reset();
    assert_ne!(call("d").await.unwrap(), again);
}

#[tokio::test]
async fn git_installs_and_updates() {
    let root = Dir::new();
    let repo = Dir::new();
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(&repo.0)
            .output()
            .unwrap();
        assert!(ok.status.success(), "{ok:?}");
    };
    git(&["init", "-q"]);
    std::fs::write(repo.0.join("oort-plugin.toml"), manifest("kit", "")).unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "one"]);
    let url = format!("file://{}", repo.0.display());
    let p = oort_plugins::clone(&root.0, &url).await.unwrap();
    assert!(p.dir.ends_with("kit"));
    assert!(oort_plugins::clone(&root.0, &url).await.is_err(), "twice");
    assert!(oort_plugins::clone(&root.0, "ext::sh -c id").await.is_err());

    std::fs::write(
        repo.0.join("oort-plugin.toml"),
        manifest("kit", "").replace("0.1.0", "0.2.0"),
    )
    .unwrap();
    git(&["commit", "-qam", "two"]);
    let p = oort_plugins::pull(&p.dir).await.unwrap();
    assert_eq!(p.manifest.plugin.version, "0.2.0");
    oort_plugins::remove(&root.0, "kit").unwrap();
    assert!(load(&root.0.join("kit")).is_err());
}

#[tokio::test]
async fn commands_run_in_the_plugin_directory() {
    let root = Dir::new();
    std::fs::write(root.0.join("f"), "{\"here\":true}").unwrap();
    let out = run_once("kit", &root.0, "cat f", &json!({}), Duration::from_secs(5)).await;
    assert_eq!(out.unwrap(), json!({"here": true}));
}

async fn example(id: &str, input: serde_json::Value) -> serde_json::Value {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins");
    let p = load(&root.join(id)).unwrap();
    let command = &p.manifest.triggers[0].command;
    run_once(id, &p.dir, command, &input, Duration::from_secs(20))
        .await
        .unwrap()
}

#[test]
fn the_scene_example_runs_no_command() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins");
    let p = load(&root.join("oort-rainy-day")).unwrap();
    assert_eq!(p.manifest.chat_scenes[0].id, "rain");
    assert!(p.manifest.commands().is_empty());
}

#[tokio::test]
async fn the_github_example_reads_events() {
    let comment = |body: &str, who: &str| {
        json!({
            "event": "webhook",
            "headers": {"x-github-event": "issue_comment", "x-github-delivery": "d1"},
            "body": {
                "action": "created", "repository": {"full_name": "o/r"},
                "issue": {"number": 208, "title": "Retry guard", "pull_request": {}},
                "comment": {"body": body, "author_association": who, "user": {"login": "x"}},
            }
        })
    };
    let id = "oort-github-plugin";
    let e = example(id, comment("@oort review", "MEMBER")).await;
    assert_eq!(e["action"], "dispatch");
    assert_eq!(e["entity_key"], "PR #208");
    assert_eq!(e["dedup_key"], "d1");
    for (body, who) in [
        ("@oort review", "NONE"),
        ("looks good", "OWNER"),
        ("@oort done <!-- oort -->", "OWNER"),
    ] {
        let e = example(id, comment(body, who)).await;
        assert_eq!(e["action"], "ignore", "{body} by {who}");
    }
}

#[tokio::test]
async fn the_jira_example_reads_events() {
    let updated = |field: &str, from: &str, to: &str| {
        json!({
            "event": "webhook", "headers": {},
            "body": {
                "webhookEvent": "jira:issue_updated", "timestamp": 1,
                "issue": {"key": "PROJ-421", "fields": {"summary": "Pool timeout"}},
                "changelog": {"items": [{"field": field, "fromString": from, "toString": to}]},
            }
        })
    };
    let id = "oort-jira-plugin";
    let e = example(id, updated("labels", "db", "db oort")).await;
    assert_eq!(e["action"], "dispatch");
    assert_eq!(e["entity_key"], "PROJ-421");
    assert_eq!(e["metadata"]["summary"], "Pool timeout");
    let e = example(id, updated("labels", "oort", "oort db")).await;
    assert_eq!(e["action"], "ignore");
}

#[tokio::test]
async fn context_providers_suggest_and_resolve() {
    let root = Dir::new();
    let script = r#"#!/bin/sh
read line
case "$line" in
  *'"suggest"'*) echo '{"items":[{"id":"pr/1","title":"Fix","token_estimate":12},{"id":"bad id","title":"x"}]}' ;;
  *'"pr/9"'*) echo '{"error":"no such PR"}' ;;
  *) echo '{"title":"PR 1","content":"diff","uri":"https://x/pr/1"}' ;;
esac
"#;
    let toml = manifest(
        "kit",
        "[[context_providers]]\nid = \"gh\"\nprefix = \"gh\"\ncommand = \"./provider\"\n",
    );
    write_files(
        &root.0,
        "kit",
        &files(&[("oort-plugin.toml", &toml), ("provider", script)]),
        false,
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(
        root.0.join("kit/provider"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let plugin = load(&root.0.join("kit")).unwrap();
    let decl = &plugin.manifest.context_providers[0];
    let runner = HookRunner::default();
    let scope = ContextScope::default();
    let items = runner
        .suggest_context(&plugin, decl, &scope, "pr", 10)
        .await
        .unwrap();
    assert_eq!(items.len(), 1, "ids with spaces are dropped");
    assert_eq!(
        (items[0].id.as_str(), items[0].token_estimate),
        ("pr/1", Some(12))
    );
    let snap = runner
        .resolve_context(&plugin, decl, &scope, "pr/1", 1000)
        .await
        .unwrap();
    assert_eq!(
        (snap.title.as_str(), snap.content.as_str()),
        ("PR 1", "diff")
    );
    assert_eq!(
        runner
            .resolve_context(&plugin, decl, &scope, "pr/9", 1000)
            .await
            .unwrap_err(),
        RunError::Refused("no such PR".into())
    );
}
