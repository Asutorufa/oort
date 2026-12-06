//! Inbound authentication (#108).
//!
//! Every `/api/*` request except a few public ones ([`is_public`]) must carry one of:
//! - a login session cookie ([`COOKIE`]), issued by `POST /api/auth/login` for the instance
//!   password (or an API token) and stored hashed in `auth_sessions`;
//! - `Authorization: Bearer <token>`: a `--api-token` or a personal API token created in
//!   Settings → Security (stored hashed in `api_tokens`);
//! - in `proxy` mode, the identity header set by a trusted reverse proxy.
//!
//! With `--auth-mode none` (the default when no credential is configured) everything passes.
//! Cookie-authenticated state-changing requests must also come from this server's own pages
//! (`Sec-Fetch-Site` / `Origin` / `Referer`), on top of `SameSite=Lax`.
//!
//! Routes:
//! - `GET    /api/auth/status`        — `{ auth_required, authenticated, mode, methods }` (public)
//! - `POST   /api/auth/login`         — `{ password }` or `{ token }` → session cookie (public)
//! - `POST   /api/auth/logout`        — ends the current login session (public)
//! - `POST   /api/auth/logout-all`    — ends every login session
//! - `GET    /api/auth/config`        — how inbound auth is configured (Settings → Security)
//! - `GET    /api/auth/sessions`      — active login sessions
//! - `DELETE /api/auth/sessions/{id}` — ends one login session
//! - `GET    /api/auth/tokens`        — personal API tokens
//! - `POST   /api/auth/tokens`        — `{ name, expires_in_days? }` → the token, shown once
//! - `DELETE /api/auth/tokens/{id}`   — revokes a token

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{ConnectInfo, Json, Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use oort_storage::auth::{
    ApiTokenRecord, AuthSessionRecord, AuthStore, NewApiToken, NewAuthSession,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::api::ApiError;
use crate::listener::ConnectionScheme;
use crate::manager::SessionManager;

/// The login session cookie.
pub const COOKIE: &str = "oort_session";
const SESSION_PREFIX: &str = "oort_sess_";
const TOKEN_PREFIX: &str = "oort_pat_";
/// Default login session lifetime (sliding).
pub const DEFAULT_SESSION_TTL_DAYS: u64 = 30;
/// A session's `last_seen_at` / expiry is written at most this often.
const TOUCH_EVERY_MS: i64 = 60_000;

/// Failed logins allowed per client address in [`LOGIN_WINDOW`].
const LOGIN_MAX_FAILURES: usize = 10;
const LOGIN_WINDOW: Duration = Duration::from_secs(15 * 60);
/// Failures before each further attempt waits (doubling, up to [`MAX_BACKOFF`]).
const FREE_FAILURES: usize = 3;
const MAX_BACKOFF: Duration = Duration::from_secs(60);

// ----- configuration -------------------------------------------------------------------------

/// `--auth-mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum AuthMode {
    /// No inbound authentication.
    None,
    /// Instance password login (session cookie), plus Bearer API tokens.
    Password,
    /// Bearer API tokens only (browsers sign in with a token).
    Token,
    /// Identity header from a trusted reverse proxy, plus Bearer API tokens.
    Proxy,
}

impl AuthMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Password => "password",
            Self::Token => "token",
            Self::Proxy => "proxy",
        }
    }
}

/// An IP address or CIDR block (`10.0.0.0/8`, `::1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IpNet {
    addr: IpAddr,
    prefix: u8,
}

impl IpNet {
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, ip.to_canonical()) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix))
                    .unwrap_or(0);
                u32::from(net) & mask == u32::from(ip) & mask
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix))
                    .unwrap_or(0);
                u128::from(net) & mask == u128::from(ip) & mask
            }
            _ => false,
        }
    }
}

impl FromStr for IpNet {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let (addr, prefix) = match s.split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (s, None),
        };
        let addr: IpAddr = addr
            .parse()
            .map_err(|_| format!("`{s}` is not an IP address or CIDR block"))?;
        let addr = addr.to_canonical();
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix {
            None => max,
            Some(p) => p
                .parse::<u8>()
                .ok()
                .filter(|p| *p <= max)
                .ok_or_else(|| format!("`{s}`: bad prefix length"))?,
        };
        Ok(Self { addr, prefix })
    }
}

impl std::fmt::Display for IpNet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let max = if self.addr.is_ipv4() { 32 } else { 128 };
        if self.prefix == max {
            write!(f, "{}", self.addr)
        } else {
            write!(f, "{}/{}", self.addr, self.prefix)
        }
    }
}

/// The auth command-line options, before their files are read.
#[derive(Debug, Clone, Default)]
pub struct AuthArgs {
    pub mode: Option<AuthMode>,
    pub password_hash: Option<String>,
    pub password_hash_file: Option<PathBuf>,
    pub api_tokens: Vec<String>,
    pub api_token_file: Option<PathBuf>,
    pub proxy_header: Option<String>,
    pub trusted_proxies: Vec<IpNet>,
    pub session_ttl_days: u64,
    pub allow_unauthenticated: bool,
}

/// Resolved inbound auth settings.
#[derive(Debug, Clone)]
pub struct AuthConfig {
    pub mode: AuthMode,
    /// Argon2id PHC string.
    pub password_hash: Option<String>,
    /// `--api-token` values.
    pub api_tokens: Vec<String>,
    pub proxy_header: Option<String>,
    pub trusted_proxies: Vec<IpNet>,
    pub session_ttl: Duration,
    pub allow_unauthenticated: bool,
    /// `addr · protocols`, shown in Settings → Security.
    pub listen: Option<String>,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            mode: AuthMode::None,
            password_hash: None,
            api_tokens: Vec::new(),
            proxy_header: None,
            trusted_proxies: default_trusted_proxies(),
            session_ttl: Duration::from_secs(DEFAULT_SESSION_TTL_DAYS * 86_400),
            allow_unauthenticated: false,
            listen: None,
        }
    }
}

pub fn default_trusted_proxies() -> Vec<IpNet> {
    vec![
        IpNet::from_str("127.0.0.1").expect("valid"),
        IpNet::from_str("::1").expect("valid"),
    ]
}

fn read_secret_file(path: &std::path::Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

impl AuthArgs {
    /// Reads the secret files and picks the mode: the one given, else `password` with a
    /// password hash, `token` with API tokens, `proxy` with a proxy header, else `none`.
    pub fn resolve(self) -> Result<AuthConfig, String> {
        let password_hash = match (self.password_hash, &self.password_hash_file) {
            (Some(h), _) => Some(h),
            (None, Some(path)) => Some(read_secret_file(path)?),
            (None, None) => None,
        }
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty());
        if let Some(h) = &password_hash {
            argon2::password_hash::phc::PasswordHash::new(h)
                .map_err(|e| format!("--auth-password-hash: not a PHC hash string ({e}); generate one with `oort-server hash-password`"))?;
        }
        let mut api_tokens: Vec<String> = self.api_tokens;
        if let Some(path) = &self.api_token_file {
            api_tokens.extend(read_secret_file(path)?.lines().map(str::to_string));
        }
        api_tokens = api_tokens
            .into_iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty() && !t.starts_with('#'))
            .collect();
        if api_tokens.iter().any(|t| t.len() < 16) {
            return Err("--api-token: tokens must be at least 16 characters".into());
        }
        let proxy_header = self
            .proxy_header
            .map(|h| h.trim().to_string())
            .filter(|h| !h.is_empty());
        let mode = self.mode.unwrap_or(if password_hash.is_some() {
            AuthMode::Password
        } else if !api_tokens.is_empty() {
            AuthMode::Token
        } else if proxy_header.is_some() {
            AuthMode::Proxy
        } else {
            AuthMode::None
        });
        if mode == AuthMode::Password && password_hash.is_none() {
            return Err(
                "--auth-mode password needs --auth-password-hash or --auth-password-hash-file"
                    .into(),
            );
        }
        let proxy_header = match mode {
            AuthMode::Proxy => Some(proxy_header.unwrap_or_else(|| "Remote-User".into())),
            _ => proxy_header,
        };
        if let Some(h) = &proxy_header {
            header::HeaderName::from_bytes(h.as_bytes())
                .map_err(|_| format!("--auth-proxy-header: `{h}` is not a header name"))?;
        }
        Ok(AuthConfig {
            mode,
            password_hash,
            api_tokens,
            proxy_header,
            trusted_proxies: if self.trusted_proxies.is_empty() {
                default_trusted_proxies()
            } else {
                self.trusted_proxies
            },
            session_ttl: Duration::from_secs(self.session_ttl_days.max(1) * 86_400),
            allow_unauthenticated: self.allow_unauthenticated,
            listen: None,
        })
    }
}

// ----- secrets ---------------------------------------------------------------------------------

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).expect("the OS random number generator failed");
    hex(&buf)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// SHA-256 of a secret, hex: what the database keeps.
pub fn digest(secret: &str) -> String {
    hex(&Sha256::digest(secret.as_bytes()))
}

/// An Argon2id PHC string for `password` (`oort-server hash-password`).
pub fn hash_password(password: &str) -> Result<String, String> {
    use argon2::password_hash::PasswordHasher;
    argon2::Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| e.to_string())
}

fn verify_password(password: &str, hash: &str) -> bool {
    use argon2::password_hash::PasswordVerifier;
    let Ok(parsed) = argon2::password_hash::phc::PasswordHash::new(hash) else {
        return false;
    };
    argon2::Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

// ----- state -----------------------------------------------------------------------------------

/// Who a request was authenticated as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Principal {
    /// Inbound auth is off.
    Open,
    /// A login session (by id).
    Session(String),
    /// A stored API token (by id), or a `--api-token` (`None`).
    Token(Option<String>),
    /// The user named by a trusted proxy.
    Proxy(String),
}

#[derive(Default)]
struct Attempts {
    failures: VecDeque<Instant>,
    locked_until: Option<Instant>,
}

/// Inbound auth settings and state, shared by the middleware and the `/api/auth` routes.
pub struct Auth {
    cfg: AuthConfig,
    store: Arc<dyn AuthStore>,
    /// SHA-256 of each `--api-token`.
    static_tokens: Vec<[u8; 32]>,
    attempts: Mutex<HashMap<IpAddr, Attempts>>,
}

impl Auth {
    pub fn new(cfg: AuthConfig, store: Arc<dyn AuthStore>) -> Self {
        let static_tokens = cfg
            .api_tokens
            .iter()
            .map(|t| Sha256::digest(t.as_bytes()).into())
            .collect();
        Self {
            cfg,
            store,
            static_tokens,
            attempts: Mutex::default(),
        }
    }

    pub fn config(&self) -> &AuthConfig {
        &self.cfg
    }

    pub fn store(&self) -> &Arc<dyn AuthStore> {
        &self.store
    }

    pub fn required(&self) -> bool {
        self.cfg.mode != AuthMode::None
    }

    fn trusted(&self, ip: IpAddr) -> bool {
        self.cfg.trusted_proxies.iter().any(|n| n.contains(ip))
    }

    /// The client's address: the peer, or what a trusted proxy reports for it
    /// (the right-most `X-Forwarded-For` entry that is not itself a trusted proxy).
    pub fn client_ip(&self, peer: Option<IpAddr>, headers: &HeaderMap) -> Option<IpAddr> {
        let peer = peer?.to_canonical();
        if !self.trusted(peer) {
            return Some(peer);
        }
        let forwarded = headers
            .get_all("x-forwarded-for")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .filter_map(|v| v.trim().parse::<IpAddr>().ok())
            .map(|ip| ip.to_canonical())
            .collect::<Vec<_>>();
        Some(
            forwarded
                .iter()
                .rev()
                .find(|ip| !self.trusted(**ip))
                .or(forwarded.first())
                .copied()
                .unwrap_or(peer),
        )
    }

    /// A Bearer token: a `--api-token` (constant-time) or a stored one.
    async fn check_token(&self, token: &str) -> Result<Option<Principal>, ApiError> {
        let sha: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        if self
            .static_tokens
            .iter()
            .fold(subtle::Choice::from(0), |acc, t| acc | t.ct_eq(&sha))
            .into()
        {
            return Ok(Some(Principal::Token(None)));
        }
        if !token.starts_with(TOKEN_PREFIX) {
            return Ok(None);
        }
        match self.store.find_api_token(&hex(&sha)).await? {
            Some(rec) => {
                let stale = rec
                    .last_used_at
                    .is_none_or(|t| crate::now_ms() - t > TOUCH_EVERY_MS);
                if stale {
                    self.store.touch_api_token(&rec.id).await?;
                }
                Ok(Some(Principal::Token(Some(rec.id))))
            }
            None => Ok(None),
        }
    }

    /// A login session cookie value; slides the session's expiry.
    async fn check_session(
        &self,
        token: &str,
        ip: Option<IpAddr>,
    ) -> Result<Option<AuthSessionRecord>, ApiError> {
        if !token.starts_with(SESSION_PREFIX) {
            return Ok(None);
        }
        let Some(rec) = self.store.find_auth_session(&digest(token)).await? else {
            return Ok(None);
        };
        let now = crate::now_ms();
        if now - rec.last_seen_at > TOUCH_EVERY_MS {
            let ip = ip.map(|ip| ip.to_string());
            self.store
                .touch_auth_session(&rec.id, ip.as_deref(), now + self.ttl_ms())
                .await?;
        }
        Ok(Some(rec))
    }

    fn ttl_ms(&self) -> i64 {
        self.cfg.session_ttl.as_millis() as i64
    }

    /// `Err(retry_after)` while `ip` is locked out.
    fn login_allowed(&self, ip: Option<IpAddr>) -> Result<(), Duration> {
        let Some(ip) = ip else { return Ok(()) };
        let mut map = self.attempts.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let Some(a) = map.get_mut(&ip) else {
            return Ok(());
        };
        while a.failures.front().is_some_and(|t| now - *t > LOGIN_WINDOW) {
            a.failures.pop_front();
        }
        match a.locked_until {
            Some(until) if until > now => Err(until - now),
            _ => Ok(()),
        }
    }

    fn login_failed(&self, ip: Option<IpAddr>) {
        let Some(ip) = ip else { return };
        let mut map = self.attempts.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        // Keeps the table bounded under a spray of addresses.
        if map.len() > 10_000 {
            map.retain(|_, a| a.failures.back().is_some_and(|t| now - *t < LOGIN_WINDOW));
        }
        let a = map.entry(ip).or_default();
        a.failures.push_back(now);
        let n = a.failures.len();
        a.locked_until = if n >= LOGIN_MAX_FAILURES {
            a.failures.front().map(|first| *first + LOGIN_WINDOW)
        } else if n > FREE_FAILURES {
            let secs = 1u64 << (n - FREE_FAILURES - 1).min(6);
            Some(now + Duration::from_secs(secs).min(MAX_BACKOFF))
        } else {
            None
        };
    }

    fn login_succeeded(&self, ip: Option<IpAddr>) {
        if let Some(ip) = ip {
            self.attempts
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&ip);
        }
    }
}

// ----- middleware ------------------------------------------------------------------------------

/// `/api/*` paths reachable without credentials.
fn is_public(path: &str) -> bool {
    matches!(
        path,
        "/api/health" | "/api/auth/status" | "/api/auth/login" | "/api/auth/logout"
    ) || path == "/api/mcp/oauth/callback"
        // Carries its own secret in the path (the ACP internal MCP bridge).
        || path.starts_with("/api/acp/mcp/")
}

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.trim().to_string())
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let v = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = v.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim())
        .filter(|t| !t.is_empty())
}

fn peer_ip(req: &Request) -> Option<IpAddr> {
    req.extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip())
}

fn unauthorized(message: &str) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(serde_json::json!({ "error": message, "code": "unauthorized" })),
    )
        .into_response()
}

/// A request authenticated by cookie that changes state must come from this server's pages.
fn same_site_request(m: &SessionManager, headers: &HeaderMap) -> bool {
    if headers
        .get("sec-fetch-site")
        .is_some_and(|v| v == "same-origin")
    {
        return true;
    }
    let public = m.terminals().public_url();
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or_else(|| {
            let referer = headers.get(header::REFERER)?.to_str().ok()?;
            let u = url::Url::parse(referer).ok()?;
            Some(u.origin().ascii_serialization())
        });
    match origin {
        Some(o) => crate::terminal::origin_allowed(&o, headers, public.as_deref()),
        // Not a browser request: nothing a page could forge.
        None => true,
    }
}

/// Rejects unauthenticated `/api/*` requests; puts the [`Principal`] in the extensions.
pub async fn middleware(
    State(m): State<Arc<SessionManager>>,
    mut req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path();
    if !path.starts_with("/api/") {
        return next.run(req).await;
    }
    let auth = m.registry().auth.clone();
    if !auth.required() {
        req.extensions_mut().insert(Principal::Open);
        return next.run(req).await;
    }
    if is_public(path) {
        return next.run(req).await;
    }
    let outcome = authenticate(&m, &auth, Creds::of(&req)).await;
    match outcome {
        Ok(Some(principal)) => {
            req.extensions_mut().insert(principal);
            next.run(req).await
        }
        Ok(None) => unauthorized("authentication required"),
        Err(resp) => *resp,
    }
}

/// What authentication looks at (a `&Request` is not `Send`).
struct Creds<'a> {
    method: &'a Method,
    path: &'a str,
    headers: &'a HeaderMap,
    peer: Option<IpAddr>,
}

impl<'a> Creds<'a> {
    fn of(req: &'a Request) -> Self {
        Self {
            method: req.method(),
            path: req.uri().path(),
            headers: req.headers(),
            peer: peer_ip(req),
        }
    }
}

async fn authenticate(
    m: &SessionManager,
    auth: &Auth,
    creds: Creds<'_>,
) -> Result<Option<Principal>, Box<Response>> {
    let headers = creds.headers;
    if let Some(token) = bearer(headers) {
        return match auth.check_token(token).await {
            Ok(Some(p)) => Ok(Some(p)),
            Ok(None) => Err(Box::new(unauthorized("invalid API token"))),
            Err(e) => Err(Box::new(e.into_response())),
        };
    }
    let peer = creds.peer;
    if auth.cfg.mode == AuthMode::Proxy
        && let Some(name) = &auth.cfg.proxy_header
        && peer.is_some_and(|ip| auth.trusted(ip.to_canonical()))
        && let Some(user) = headers
            .get(name.as_str())
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|u| !u.is_empty())
    {
        return Ok(Some(Principal::Proxy(user.to_string())));
    }
    let Some(cookie) = cookie_value(headers, COOKIE) else {
        return Ok(None);
    };
    let ip = auth.client_ip(peer, headers);
    let Some(session) = auth
        .check_session(&cookie, ip)
        .await
        .map_err(|e| Box::new(e.into_response()))?
    else {
        return Ok(None);
    };
    let safe = matches!(*creds.method, Method::GET | Method::HEAD | Method::OPTIONS);
    if !safe && !same_site_request(m, headers) {
        tracing::warn!(path = %creds.path, "cross-site request refused (CSRF)");
        return Err(Box::new(
            ApiError::Forbidden("cross-site request refused".into()).into_response(),
        ));
    }
    Ok(Some(Principal::Session(session.id)))
}

// ----- routes ----------------------------------------------------------------------------------

type AppState = Arc<SessionManager>;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/status", get(status))
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/auth/logout-all", post(logout_all))
        .route("/auth/config", get(config))
        .route("/auth/sessions", get(list_sessions))
        .route("/auth/sessions/{id}", delete(revoke_session))
        .route("/auth/tokens", get(list_tokens).post(create_token))
        .route("/auth/tokens/{id}", delete(revoke_token))
}

#[derive(Debug, Serialize)]
pub struct AuthStatus {
    pub auth_required: bool,
    pub authenticated: bool,
    pub mode: AuthMode,
    /// What the login form may offer.
    pub methods: Vec<&'static str>,
}

fn methods(auth: &Auth) -> Vec<&'static str> {
    let mut m = Vec::new();
    if auth.cfg.password_hash.is_some() {
        m.push("password");
    }
    if auth.required() {
        m.push("token");
    }
    m
}

async fn status(
    State(m): State<AppState>,
    method: Method,
    headers: HeaderMap,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
) -> Json<AuthStatus> {
    let auth = m.registry().auth.clone();
    let creds = Creds {
        method: &method,
        path: "/api/auth/status",
        headers: &headers,
        peer: peer.map(|c| c.0.0.ip()),
    };
    let authenticated =
        !auth.required() || matches!(authenticate(&m, &auth, creds).await, Ok(Some(_)));
    Json(AuthStatus {
        auth_required: auth.required(),
        authenticated,
        mode: auth.cfg.mode,
        methods: methods(&auth),
    })
}

#[derive(Debug, Deserialize)]
struct LoginRequest {
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    token: Option<String>,
}

fn session_cookie(value: &str, max_age: i64, secure: bool) -> HeaderValue {
    let mut c = format!("{COOKIE}={value}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}");
    if secure {
        c.push_str("; Secure");
    }
    HeaderValue::from_str(&c).expect("cookie is ASCII")
}

fn is_https(req: &Request) -> bool {
    let conn = req.extensions().get::<ConnectionScheme>().copied();
    crate::oauth::request_scheme(req.headers(), conn) == "https"
}

async fn login(State(m): State<AppState>, req: Request) -> Response {
    let auth = m.registry().auth.clone();
    let ip = auth.client_ip(peer_ip(&req), req.headers());
    if let Err(wait) = auth.login_allowed(ip) {
        let secs = wait.as_secs().max(1);
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, secs.to_string())],
            Json(serde_json::json!({
                "error": "too many failed sign-in attempts",
                "code": "rate_limited",
                "retry_after": secs,
            })),
        )
            .into_response();
    }
    let secure = is_https(&req);
    let user_agent = req
        .headers()
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.chars().take(300).collect::<String>());
    let body = match axum::body::to_bytes(req.into_body(), 64 * 1024).await {
        Ok(b) => b,
        Err(_) => return ApiError::BadRequest("body too large".into()).into_response(),
    };
    let body: LoginRequest = match serde_json::from_slice(&body) {
        Ok(b) => b,
        Err(e) => return ApiError::BadRequest(format!("invalid JSON: {e}")).into_response(),
    };
    if !auth.required() {
        return ApiError::BadRequest("inbound authentication is off".into()).into_response();
    }
    let ok = if let Some(password) = body.password.as_deref().filter(|p| !p.is_empty()) {
        match auth.cfg.password_hash.clone() {
            // Argon2 is deliberately slow: off the async workers.
            Some(hash) => {
                let password = password.to_string();
                tokio::task::spawn_blocking(move || verify_password(&password, &hash))
                    .await
                    .unwrap_or(false)
            }
            None => false,
        }
    } else if let Some(token) = body
        .token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        match auth.check_token(token).await {
            Ok(p) => p.is_some(),
            Err(e) => return e.into_response(),
        }
    } else {
        return ApiError::BadRequest("password or token required".into()).into_response();
    };
    if !ok {
        auth.login_failed(ip);
        tracing::warn!(ip = ?ip, "failed sign-in attempt");
        return unauthorized("invalid credentials");
    }
    auth.login_succeeded(ip);

    let secret = format!("{SESSION_PREFIX}{}", random_hex(32));
    let ttl = auth.ttl_ms();
    let created = auth
        .store
        .create_auth_session(NewAuthSession {
            id: crate::new_id(),
            token_hash: digest(&secret),
            user_agent,
            ip: ip.map(|ip| ip.to_string()),
            expires_at: crate::now_ms() + ttl,
        })
        .await;
    if let Err(e) = created {
        return ApiError::from(e).into_response();
    }
    tracing::info!(ip = ?ip, "signed in");
    let mut resp = Json(AuthStatus {
        auth_required: true,
        authenticated: true,
        mode: auth.cfg.mode,
        methods: methods(&auth),
    })
    .into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        session_cookie(&secret, ttl / 1000, secure),
    );
    resp
}

fn clear_cookie(resp: &mut Response, secure: bool) {
    resp.headers_mut()
        .insert(header::SET_COOKIE, session_cookie("", 0, secure));
}

async fn logout(State(m): State<AppState>, req: Request) -> Response {
    let auth = m.registry().auth.clone();
    if let Some(cookie) = cookie_value(req.headers(), COOKIE)
        && let Ok(Some(rec)) = auth.store.find_auth_session(&digest(&cookie)).await
        && let Err(e) = auth.store.delete_auth_session(&rec.id).await
    {
        return ApiError::from(e).into_response();
    }
    let mut resp = StatusCode::NO_CONTENT.into_response();
    clear_cookie(&mut resp, is_https(&req));
    resp
}

async fn logout_all(State(m): State<AppState>, req: Request) -> Response {
    let auth = m.registry().auth.clone();
    match auth.store.delete_all_auth_sessions().await {
        Ok(n) => {
            tracing::info!(n, "signed out all devices");
            let mut resp = Json(serde_json::json!({ "revoked": n })).into_response();
            clear_cookie(&mut resp, is_https(&req));
            resp
        }
        Err(e) => ApiError::from(e).into_response(),
    }
}

#[derive(Debug, Serialize)]
pub struct AuthConfigView {
    pub mode: AuthMode,
    pub auth_required: bool,
    pub password_configured: bool,
    /// How many `--api-token`s were given.
    pub cli_tokens: usize,
    pub proxy_header: Option<String>,
    pub trusted_proxies: Vec<String>,
    pub session_ttl_days: u64,
    pub listen: Option<String>,
    /// How the current request was authenticated (`open`, `session`, `token`, `proxy`).
    pub via: &'static str,
    pub proxy_user: Option<String>,
}

async fn config(
    State(m): State<AppState>,
    principal: Option<axum::Extension<Principal>>,
) -> Json<AuthConfigView> {
    let auth = m.registry().auth.clone();
    let cfg = &auth.cfg;
    let (via, proxy_user) = match principal.map(|p| p.0) {
        Some(Principal::Session(_)) => ("session", None),
        Some(Principal::Token(_)) => ("token", None),
        Some(Principal::Proxy(u)) => ("proxy", Some(u)),
        _ => ("open", None),
    };
    Json(AuthConfigView {
        mode: cfg.mode,
        auth_required: auth.required(),
        password_configured: cfg.password_hash.is_some(),
        cli_tokens: cfg.api_tokens.len(),
        proxy_header: cfg.proxy_header.clone(),
        trusted_proxies: cfg
            .trusted_proxies
            .iter()
            .map(ToString::to_string)
            .collect(),
        session_ttl_days: cfg.session_ttl.as_secs() / 86_400,
        listen: cfg.listen.clone(),
        via,
        proxy_user,
    })
}

#[derive(Debug, Serialize)]
pub struct SessionView {
    #[serde(flatten)]
    pub record: AuthSessionRecord,
    /// The session this request was made with.
    pub current: bool,
}

async fn list_sessions(
    State(m): State<AppState>,
    principal: Option<axum::Extension<Principal>>,
) -> Result<Json<Vec<SessionView>>, ApiError> {
    let current = match principal.map(|p| p.0) {
        Some(Principal::Session(id)) => Some(id),
        _ => None,
    };
    let list = m.registry().auth.store.list_auth_sessions().await?;
    Ok(Json(
        list.into_iter()
            .map(|record| SessionView {
                current: current.as_deref() == Some(record.id.as_str()),
                record,
            })
            .collect(),
    ))
}

async fn revoke_session(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    if m.registry().auth.store.delete_auth_session(&id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::NotFound(format!("login session `{id}`")))
    }
}

async fn list_tokens(State(m): State<AppState>) -> Result<Json<Vec<ApiTokenRecord>>, ApiError> {
    Ok(Json(m.registry().auth.store.list_api_tokens().await?))
}

#[derive(Debug, Deserialize)]
struct CreateTokenRequest {
    name: String,
    #[serde(default)]
    expires_in_days: Option<u32>,
}

#[derive(Debug, Serialize)]
struct CreatedToken {
    #[serde(flatten)]
    record: ApiTokenRecord,
    /// The secret: shown this once.
    token: String,
}

async fn create_token(
    State(m): State<AppState>,
    Json(req): Json<CreateTokenRequest>,
) -> Result<Json<CreatedToken>, ApiError> {
    let name = req.name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(ApiError::BadRequest(
            "token name must be 1–100 characters".into(),
        ));
    }
    let token = format!("{TOKEN_PREFIX}{}", random_hex(24));
    let record = m
        .registry()
        .auth
        .store
        .create_api_token(NewApiToken {
            id: crate::new_id(),
            name: name.to_string(),
            prefix: token[..TOKEN_PREFIX.len() + 4].to_string(),
            token_hash: digest(&token),
            expires_at: req
                .expires_in_days
                .filter(|d| *d > 0)
                .map(|d| crate::now_ms() + i64::from(d) * 86_400_000),
        })
        .await?;
    Ok(Json(CreatedToken { record, token }))
}

async fn revoke_token(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    if m.registry().auth.store.delete_api_token(&id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::NotFound(format!("API token `{id}`")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cidr_matching() {
        let n: IpNet = "10.0.0.0/8".parse().unwrap();
        assert!(n.contains("10.1.2.3".parse().unwrap()));
        assert!(!n.contains("11.0.0.1".parse().unwrap()));
        assert!(n.contains("::ffff:10.0.0.1".parse().unwrap()), "v4-mapped");
        let one: IpNet = "::1".parse().unwrap();
        assert!(one.contains("::1".parse().unwrap()));
        assert!(!one.contains("::2".parse().unwrap()));
        let all: IpNet = "0.0.0.0/0".parse().unwrap();
        assert!(all.contains("8.8.8.8".parse().unwrap()));
        assert!("1.2.3.4/33".parse::<IpNet>().is_err());
        assert!("nope".parse::<IpNet>().is_err());
        assert_eq!(n.to_string(), "10.0.0.0/8");
        assert_eq!(one.to_string(), "::1");
    }

    #[test]
    fn password_hash_roundtrip() {
        let h = hash_password("correct horse").unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(verify_password("correct horse", &h));
        assert!(!verify_password("wrong", &h));
        assert!(!verify_password("x", "not-a-hash"));
    }

    #[test]
    fn resolve_infers_mode() {
        let h = hash_password("pw").unwrap();
        let cfg = AuthArgs {
            password_hash: Some(h.clone()),
            ..Default::default()
        }
        .resolve()
        .unwrap();
        assert_eq!(cfg.mode, AuthMode::Password);
        let cfg = AuthArgs {
            api_tokens: vec!["0123456789abcdef".into()],
            ..Default::default()
        }
        .resolve()
        .unwrap();
        assert_eq!(cfg.mode, AuthMode::Token);
        assert_eq!(AuthArgs::default().resolve().unwrap().mode, AuthMode::None);
        let cfg = AuthArgs {
            mode: Some(AuthMode::Proxy),
            ..Default::default()
        }
        .resolve()
        .unwrap();
        assert_eq!(cfg.proxy_header.as_deref(), Some("Remote-User"));
        assert!(
            AuthArgs {
                mode: Some(AuthMode::Password),
                ..Default::default()
            }
            .resolve()
            .is_err()
        );
        assert!(
            AuthArgs {
                password_hash: Some("plain".into()),
                ..Default::default()
            }
            .resolve()
            .is_err()
        );
        assert!(
            AuthArgs {
                api_tokens: vec!["short".into()],
                ..Default::default()
            }
            .resolve()
            .is_err()
        );
    }

    #[test]
    fn cookie_and_bearer_parsing() {
        let mut h = HeaderMap::new();
        h.insert(
            header::COOKIE,
            "a=1; oort_session=oort_sess_x ; b=2".parse().unwrap(),
        );
        h.insert(header::AUTHORIZATION, "Bearer  tok ".parse().unwrap());
        assert_eq!(cookie_value(&h, COOKIE).as_deref(), Some("oort_sess_x"));
        assert_eq!(bearer(&h), Some("tok"));
    }

    #[test]
    fn rate_limit_backs_off_and_locks() {
        let auth = Auth::new(AuthConfig::default(), Arc::new(DummyStore));
        let ip = Some("203.0.113.9".parse().unwrap());
        for _ in 0..FREE_FAILURES {
            auth.login_failed(ip);
            assert!(auth.login_allowed(ip).is_ok());
        }
        auth.login_failed(ip);
        assert!(
            auth.login_allowed(ip).is_err(),
            "backoff after free failures"
        );
        auth.login_succeeded(ip);
        assert!(auth.login_allowed(ip).is_ok());
        for _ in 0..LOGIN_MAX_FAILURES {
            auth.login_failed(ip);
        }
        let wait = auth.login_allowed(ip).unwrap_err();
        assert!(wait > Duration::from_secs(14 * 60), "locked for the window");
        assert!(
            auth.login_allowed(Some("203.0.113.10".parse().unwrap()))
                .is_ok()
        );
    }

    #[test]
    fn client_ip_trusts_only_proxies() {
        let cfg = AuthConfig::default();
        let auth = Auth::new(cfg, Arc::new(DummyStore));
        let mut h = HeaderMap::new();
        h.insert(
            "x-forwarded-for",
            "198.51.100.7, 127.0.0.1".parse().unwrap(),
        );
        assert_eq!(
            auth.client_ip(Some("127.0.0.1".parse().unwrap()), &h),
            Some("198.51.100.7".parse().unwrap())
        );
        assert_eq!(
            auth.client_ip(Some("203.0.113.1".parse().unwrap()), &h),
            Some("203.0.113.1".parse().unwrap()),
            "an untrusted peer can't claim another address"
        );
    }

    struct DummyStore;
    #[async_trait::async_trait]
    impl AuthStore for DummyStore {
        async fn create_auth_session(
            &self,
            _: NewAuthSession,
        ) -> Result<(), oort_agent::StoreError> {
            Ok(())
        }
        async fn find_auth_session(
            &self,
            _: &str,
        ) -> Result<Option<AuthSessionRecord>, oort_agent::StoreError> {
            Ok(None)
        }
        async fn touch_auth_session(
            &self,
            _: &str,
            _: Option<&str>,
            _: i64,
        ) -> Result<(), oort_agent::StoreError> {
            Ok(())
        }
        async fn list_auth_sessions(
            &self,
        ) -> Result<Vec<AuthSessionRecord>, oort_agent::StoreError> {
            Ok(vec![])
        }
        async fn delete_auth_session(&self, _: &str) -> Result<bool, oort_agent::StoreError> {
            Ok(false)
        }
        async fn delete_all_auth_sessions(&self) -> Result<u64, oort_agent::StoreError> {
            Ok(0)
        }
        async fn create_api_token(
            &self,
            _: NewApiToken,
        ) -> Result<ApiTokenRecord, oort_agent::StoreError> {
            unreachable!()
        }
        async fn find_api_token(
            &self,
            _: &str,
        ) -> Result<Option<ApiTokenRecord>, oort_agent::StoreError> {
            Ok(None)
        }
        async fn touch_api_token(&self, _: &str) -> Result<(), oort_agent::StoreError> {
            Ok(())
        }
        async fn list_api_tokens(&self) -> Result<Vec<ApiTokenRecord>, oort_agent::StoreError> {
            Ok(vec![])
        }
        async fn delete_api_token(&self, _: &str) -> Result<bool, oort_agent::StoreError> {
            Ok(false)
        }
    }
}
