//! Mermaid diagrams for callers without a browser (#324).
//!
//! The web client draws its diagrams itself and sends them along. For a script or a bot, a
//! Chromium-based browser installed on this machine is started without a window for the length of
//! the request. It opens `mermaid-render.html` of the web UI, which draws every diagram with the
//! code the client uses and posts each one back as soon as it is done.
//!
//! The page comes from a listener of its own on a random loopback port, so it does not matter how
//! the server itself is reached (TLS, a proxy, another address). The job is handed out once, to
//! whoever has the random ticket, and the browser can reach nothing but this listener.
//!
//! Nothing is kept, and nothing here fails a request: what was not drawn stays a code block.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Json, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::post;
use oort_share::Look;
use oort_share::richtext::Diagrams;
use serde::{Deserialize, Serialize};
use tokio::process::{Child, Command};
use tokio::sync::{Semaphore, mpsc};
use tokio::time::{Instant, sleep_until, timeout};

use crate::apps_preflight::{find_chromium_based, find_on_path};
use crate::config::ShareBrowser;

/// The page of the web UI that draws.
const PAGE: &str = "mermaid-render.html";
/// Browsers that run at the same time.
const MAX_BROWSERS: usize = 2;
/// Longest wait for one of them to finish.
const QUEUE_TIMEOUT: Duration = Duration::from_secs(20);
/// Longest life of a browser.
const DRAW_TIMEOUT: Duration = Duration::from_secs(20);
/// Largest picture of one diagram, as JSON.
const MAX_DRAWN_BYTES: usize = 8 * 1024 * 1024;
/// How much of what a browser complained about goes to the log.
const MAX_STDERR: usize = 2000;
/// Mermaid writes style elements; nothing else comes from anywhere but the listener.
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
                   font-src 'self' data:; img-src data:; connect-src 'self'; base-uri 'none'; \
                   form-action 'none'";

pub(crate) struct DiagramRenderer {
    browser: ShareBrowser,
    web_dist: Option<PathBuf>,
    slots: Semaphore,
    timeout: Duration,
}

impl Default for DiagramRenderer {
    fn default() -> Self {
        Self::new(ShareBrowser::Off, None)
    }
}

impl DiagramRenderer {
    pub(crate) fn new(browser: ShareBrowser, web_dist: Option<PathBuf>) -> Self {
        Self {
            browser,
            web_dist,
            slots: Semaphore::new(MAX_BROWSERS),
            timeout: DRAW_TIMEOUT,
        }
    }

    fn find_browser(&self) -> Option<PathBuf> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        match &self.browser {
            ShareBrowser::Off => None,
            ShareBrowser::Auto => {
                let found = find_chromium_based(&path);
                if found.is_none() {
                    tracing::debug!("no browser to draw diagrams with (see --share-browser)");
                }
                found
            }
            ShareBrowser::Path(p) => {
                let found = if p.is_file() {
                    Some(p.clone())
                } else {
                    p.to_str()
                        .filter(|name| !name.contains(['/', '\\']))
                        .and_then(|name| find_on_path(name, &path))
                };
                if found.is_none() {
                    tracing::warn!(browser = %p.display(), "the browser for shared pages does not exist");
                }
                found
            }
        }
    }

    /// Draws what it can of `sources`, all in one browser.
    pub(crate) async fn draw(&self, sources: Vec<String>, look: Look) -> Diagrams {
        let Some(browser) = self.find_browser() else {
            return Diagrams::new();
        };
        if !crate::web::has_file(self.web_dist.as_deref(), PAGE) {
            tracing::warn!(
                "diagrams of a shared page are not drawn: this server has no web UI with {PAGE}"
            );
            return Diagrams::new();
        }
        let Ok(Ok(_slot)) = timeout(QUEUE_TIMEOUT, self.slots.acquire()).await else {
            tracing::warn!("diagrams of a shared page are not drawn: too many at once");
            return Diagrams::new();
        };
        let wanted = sources.len();
        let mut drawn = Diagrams::new();
        if let Err(e) = self.run(&browser, sources, look, &mut drawn).await {
            tracing::warn!(browser = %browser.display(), error = %e, "drawing diagrams of a shared page failed");
        }
        tracing::debug!(
            wanted,
            drawn = drawn.len(),
            "drew diagrams of a shared page"
        );
        drawn
    }

    async fn run(
        &self,
        program: &Path,
        sources: Vec<String>,
        look: Look,
        drawn: &mut Diagrams,
    ) -> Result<(), String> {
        let deadline = Instant::now() + self.timeout;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| e.to_string())?;
        let address = listener.local_addr().map_err(|e| e.to_string())?;
        let ticket = oort_mcp::oauth::random_token(32);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let job = Job {
            sources: sources.clone(),
            look,
        };
        let app = page_server(&ticket, job, tx, self.web_dist.as_deref());
        // Runs as a part of this future: it ends with the request.
        let serve = std::future::IntoFuture::into_future(axum::serve(listener, app));
        tokio::pin!(serve);

        let mut browser = Browser::start(program, &format!("http://{address}/{PAGE}#{ticket}"))?;
        loop {
            tokio::select! {
                biased;
                message = rx.recv() => match message {
                    Some(Message::Drawn(d)) => {
                        // Anything that is no picture is left out when it is put in.
                        if let Some(source) = sources.get(d.index) {
                            drawn.insert(source.clone(), d.image);
                        }
                    }
                    Some(Message::Done) | None => return Ok(()),
                },
                status = browser.child.wait() => {
                    let status = status.map_or_else(|e| e.to_string(), |s| s.to_string());
                    return Err(format!("the browser ended early ({status}): {}", browser.complaint()));
                }
                () = sleep_until(deadline) => {
                    return Err(format!("not done after {:?}: {}", self.timeout, browser.complaint()));
                }
                result = &mut serve => return Err(format!("the listener ended: {result:?}")),
            }
        }
    }
}

// ----- what the page talks to ----------------------------------------------------------------

#[derive(Serialize)]
struct Job {
    sources: Vec<String>,
    look: Look,
}

#[derive(Deserialize)]
struct Drawn {
    index: usize,
    image: String,
}

enum Message {
    Drawn(Drawn),
    Done,
}

struct Desk {
    job: Mutex<Option<Job>>,
    tx: mpsc::UnboundedSender<Message>,
}

fn page_server(
    ticket: &str,
    job: Job,
    tx: mpsc::UnboundedSender<Message>,
    web_dist: Option<&Path>,
) -> Router {
    let desk = Arc::new(Desk {
        job: Mutex::new(Some(job)),
        tx,
    });
    let app = Router::new()
        .route(&format!("/job/{ticket}"), post(take_job))
        .route(&format!("/drawn/{ticket}"), post(take_drawn))
        .route(&format!("/done/{ticket}"), post(take_done))
        .layer(DefaultBodyLimit::max(MAX_DRAWN_BYTES))
        .with_state(desk);
    crate::web::files(app, web_dist).layer(axum::middleware::map_response(policy))
}

async fn policy(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    response
}

async fn take_job(State(desk): State<Arc<Desk>>) -> Result<Json<Job>, StatusCode> {
    let job = desk.job.lock().expect("not poisoned").take();
    job.map(Json).ok_or(StatusCode::GONE)
}

async fn take_drawn(State(desk): State<Arc<Desk>>, Json(drawn): Json<Drawn>) -> StatusCode {
    let _ = desk.tx.send(Message::Drawn(drawn));
    StatusCode::NO_CONTENT
}

async fn take_done(State(desk): State<Arc<Desk>>) -> StatusCode {
    let _ = desk.tx.send(Message::Done);
    StatusCode::NO_CONTENT
}

// ----- the browser ---------------------------------------------------------------------------

/// A running browser with a profile of its own. Dropping it, also because the request was
/// cancelled, ends all of its processes and removes the profile.
struct Browser {
    child: Child,
    profile: Profile,
}

impl Browser {
    fn start(program: &Path, url: &str) -> Result<Self, String> {
        let profile = Profile::new().map_err(|e| format!("no folder for its profile: {e}"))?;
        let stderr = std::fs::File::create(profile.stderr()).map_err(|e| e.to_string())?;
        let mut cmd = Command::new(program);
        cmd.args([
            "--headless=new",
            "--disable-gpu",
            "--disable-extensions",
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-default-apps",
            "--disable-sync",
            "--disable-breakpad",
            "--metrics-recording-only",
            "--no-default-browser-check",
            "--no-first-run",
            "--mute-audio",
            // Never asks for the keychain of the desktop.
            "--password-store=basic",
            "--use-mock-keychain",
            // Nothing but the listener can be reached, with or without a proxy.
            "--no-proxy-server",
            "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
        ]);
        if needs_no_sandbox() {
            // `/dev/shm` of a container is often too small.
            cmd.args(["--no-sandbox", "--disable-dev-shm-usage"]);
        }
        // Without a profile of its own, a browser the user has open would take over the page.
        let mut dir = std::ffi::OsString::from("--user-data-dir=");
        dir.push(&profile.0);
        cmd.arg(dir)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr)
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        let child = cmd.spawn().map_err(|e| format!("cannot be started: {e}"))?;
        Ok(Self { child, profile })
    }

    /// The end of what it wrote to stderr.
    fn complaint(&self) -> String {
        let all = std::fs::read(self.profile.stderr()).unwrap_or_default();
        let end = &all[all.len().saturating_sub(MAX_STDERR)..];
        String::from_utf8_lossy(end).trim().to_string()
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        // `id()` is `Some` only until the child is reaped, so the group is still its own.
        oort_workspace_fs::kill_group(self.child.id());
        let _ = self.child.start_kill();
    }
}

/// Chromium cannot set up its sandbox as root, nor in most containers. The page it opens is ours,
/// and Mermaid runs with `securityLevel: "strict"`.
fn needs_no_sandbox() -> bool {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: a plain syscall that cannot fail.
        let root = unsafe { libc::geteuid() } == 0;
        root || ["/.dockerenv", "/run/.containerenv"]
            .iter()
            .any(|p| Path::new(p).exists())
            || std::env::var_os("KUBERNETES_SERVICE_HOST").is_some()
    }
    #[cfg(not(target_os = "linux"))]
    false
}

/// A new folder only this user can open, removed when dropped.
struct Profile(PathBuf);

impl Profile {
    fn new() -> std::io::Result<Self> {
        let dir = std::env::temp_dir().join(format!("oort-browser-{}", crate::new_id()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dir)?;
        Ok(Self(dir))
    }

    fn stderr(&self) -> PathBuf {
        self.0.join("oort-stderr.log")
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let dir = std::mem::take(&mut self.0);
        // The killed processes may need a moment to let go of their files.
        std::thread::spawn(move || {
            for _ in 0..50 {
                match std::fs::remove_dir_all(&dir) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    _ => return,
                }
            }
            tracing::warn!(dir = %dir.display(), "a browser profile was left behind");
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("oort-render-test-{}", crate::new_id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn with_page() -> Self {
            let dir = Self::new();
            std::fs::write(dir.0.join(PAGE), "<!doctype html>").unwrap();
            dir
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_configured_browser_is_the_only_one() {
        let find = |b| DiagramRenderer::new(b, None).find_browser();
        assert_eq!(find(ShareBrowser::Off), None);
        assert_eq!(find(ShareBrowser::Path("/no/such/browser".into())), None);
        assert_eq!(find(ShareBrowser::Path("no-such-browser".into())), None);
    }

    #[tokio::test]
    async fn the_job_is_handed_out_once_and_only_for_its_ticket() {
        let ui = Dir::with_page();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let job = Job {
            sources: vec!["a".into()],
            look: Look::default(),
        };
        let app = page_server("ticket", job, tx, Some(&ui.0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let page = client.get(format!("{base}/{PAGE}")).send().await.unwrap();
        assert_eq!(page.headers()["content-security-policy"], CSP);
        let post = |path: &str| client.post(format!("{base}/{path}"));
        assert!(
            !post("job/other")
                .send()
                .await
                .unwrap()
                .status()
                .is_success()
        );
        let job: serde_json::Value = post("job/ticket")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(job["sources"][0], "a");
        assert_eq!(job["look"]["theme"], "forest");
        assert_eq!(post("job/ticket").send().await.unwrap().status(), 410);

        let drawn = serde_json::json!({ "index": 0, "image": "x" });
        post("drawn/ticket").json(&drawn).send().await.unwrap();
        post("done/ticket").send().await.unwrap();
        assert!(matches!(rx.recv().await, Some(Message::Drawn(d)) if d.index == 0));
        assert!(matches!(rx.recv().await, Some(Message::Done)));
    }

    #[cfg(unix)]
    mod processes {
        use super::*;

        /// A program in `dir` that stands in for a browser.
        fn script(dir: &Dir, body: &str) -> ShareBrowser {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.0.join("browser");
            std::fs::write(
                &path,
                format!("#!/bin/sh\ncd \"{}\"\n{body}\n", dir.0.display()),
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            ShareBrowser::Path(path)
        }

        async fn until(what: &str, done: impl Fn() -> bool) {
            for _ in 0..200 {
                if done() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("never happened: {what}");
        }

        /// Everything the script started is gone, and so is its profile.
        async fn nothing_left(dir: &Dir) {
            let read = |name: &str| std::fs::read_to_string(dir.0.join(name)).unwrap();
            let pid: libc::pid_t = read("pid").trim().parse().unwrap();
            // SAFETY: signal 0 only asks whether the process is there.
            until(
                "the child is gone",
                || unsafe { libc::kill(pid, 0) } != 0 || zombie(pid),
            )
            .await;
            let args = read("args");
            let profile = args
                .lines()
                .find_map(|a| a.strip_prefix("--user-data-dir="))
                .unwrap();
            until("the profile is gone", || !Path::new(profile).exists()).await;
        }

        /// Nobody may be there to reap an orphan in a container.
        fn zombie(pid: libc::pid_t) -> bool {
            std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| s.contains(") Z "))
        }

        const HANG: &str =
            "printf '%s\\n' \"$@\" > args\nsleep 60 &\necho $! > pid.new\nmv pid.new pid\nwait";

        #[tokio::test]
        async fn a_browser_that_hangs_is_killed_with_its_children() {
            let dir = Dir::with_page();
            let mut r = DiagramRenderer::new(script(&dir, HANG), Some(dir.0.clone()));
            r.timeout = Duration::from_secs(1);
            assert!(r.draw(vec!["a".into()], Look::default()).await.is_empty());
            nothing_left(&dir).await;
        }

        #[tokio::test]
        async fn a_cancelled_request_ends_its_browser() {
            let dir = Dir::with_page();
            let r = DiagramRenderer::new(script(&dir, HANG), Some(dir.0.clone()));
            tokio::select! {
                _ = r.draw(vec!["a".into()], Look::default()) => panic!("it hangs"),
                () = until("it runs", || dir.0.join("pid").exists()) => {}
            }
            nothing_left(&dir).await;
            assert_eq!(r.slots.available_permits(), MAX_BROWSERS);
        }

        #[tokio::test]
        async fn a_browser_that_fails_is_not_waited_for() {
            let dir = Dir::with_page();
            let r = DiagramRenderer::new(
                script(&dir, "echo no display >&2; exit 3"),
                Some(dir.0.clone()),
            );
            let mut drawn = Diagrams::new();
            let program = r.find_browser().unwrap();
            let error = r
                .run(&program, vec!["a".into()], Look::default(), &mut drawn)
                .await
                .unwrap_err();
            assert!(error.contains("no display"), "{error}");
        }

        #[tokio::test]
        async fn without_the_web_ui_no_browser_starts() {
            let dir = Dir::new();
            let r = DiagramRenderer::new(script(&dir, "touch ran"), Some(dir.0.clone()));
            assert!(r.draw(vec!["a".into()], Look::default()).await.is_empty());
            assert!(!dir.0.join("ran").exists());
        }
    }
}
