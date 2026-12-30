//! Finding the server, proving who this is, and coming back when the connection is lost.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use oort_node_proto::{
    Auth, ControlMessage, GoodbyeReason, Hello, HelloAck, Incoming, MAX_MESSAGE_BYTES, NodeInfo,
    PROTOCOL_VERSION, RejectCode, WS_PATH,
};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};
use url::Url;

use crate::config::{self, Config, Identity};
use crate::log;
use crate::roots::{Policy, display};
use crate::serve::{self, End};
use crate::status::{Reporter, State};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const FIRST_DELAY: Duration = Duration::from_secs(1);
const MAX_DELAY: Duration = Duration::from_secs(60);
/// A connection that lasted this long starts over with short delays.
const STABLE: Duration = Duration::from_secs(60);

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// The server's base URL as it is saved: http(s), without credentials, query or fragment, with a
/// trailing slash.
pub fn server_url(raw: &str) -> Result<Url, String> {
    let raw = raw.trim();
    let mut url = Url::parse(raw).map_err(|e| format!("--server {raw}: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(format!(
            "--server {raw}: must be an http:// or https:// URL"
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("--server must not contain credentials".into());
    }
    url.set_query(None);
    url.set_fragment(None);
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    Ok(url)
}

fn socket_url(server: &Url) -> Url {
    let mut url = server
        .join(WS_PATH.trim_start_matches('/'))
        .expect("a fixed path joins");
    let scheme = if server.scheme() == "http" {
        "ws"
    } else {
        "wss"
    };
    url.set_scheme(scheme).expect("ws schemes are compatible");
    url
}

/// Whether what is sent there can be read on the way.
fn is_exposed(server: &Url) -> bool {
    let local = match server.host() {
        Some(url::Host::Domain(d)) => d == "localhost" || d.ends_with(".localhost"),
        Some(url::Host::Ipv4(a)) => a.is_loopback(),
        Some(url::Host::Ipv6(a)) => a.is_loopback(),
        None => false,
    };
    server.scheme() == "http" && !local
}

/// Why there is no connection.
enum Failure {
    /// Trying again cannot help.
    Final(String),
    Retry(String),
}

pub struct Connect {
    pub server: Url,
    pub config_path: PathBuf,
    pub name: String,
    pub policy: Policy,
}

impl Connect {
    /// Stays connected; returns only when reconnecting would be wrong.
    pub async fn run(self, mut auth: Auth) -> Result<(), String> {
        if is_exposed(&self.server) {
            log("warning: http:// sends the node's token and all data unencrypted; use https://");
        }
        let policy = Arc::new(self.policy.clone());
        let mut report = Reporter::new(&self.config_path, self.policy.declared());
        let mut delay = FIRST_DELAY;
        loop {
            report.touch();
            let lost = match self.connect(&auth).await {
                Err(Failure::Final(e)) => return Err(e),
                Err(Failure::Retry(e)) => e,
                Ok((socket, ack)) => {
                    auth = self.connected(&ack, auth)?;
                    log(format!("connected to {} as `{}`", self.server, ack.name));
                    report.set(State::Connected, None);
                    let started = Instant::now();
                    let mut touched = started;
                    let heartbeat = Duration::from_secs(ack.heartbeat_secs.clamp(1, 300));
                    let end = serve::run(socket, policy.clone(), heartbeat, || {
                        if touched.elapsed() > Duration::from_secs(30) {
                            touched = Instant::now();
                            report.touch();
                        }
                    })
                    .await;
                    if started.elapsed() > STABLE {
                        delay = FIRST_DELAY;
                    }
                    match end {
                        End::Goodbye(GoodbyeReason::Replaced) => {
                            return Err("another oort-node connected with this identity".into());
                        }
                        End::Goodbye(GoodbyeReason::Revoked) => {
                            return Err(
                                "this node was removed on the server; connect it again with a new \
                                 token"
                                    .into(),
                            );
                        }
                        End::Goodbye(GoodbyeReason::Shutdown) => "the server is restarting".into(),
                        End::Lost(e) => e,
                    }
                }
            };
            let wait = jitter(delay);
            log(format!("{lost}; retrying in {:.0}s", wait.as_secs_f32()));
            report.set(State::Connecting, Some(lost));
            tokio::time::sleep(wait).await;
            delay = (delay * 2).min(MAX_DELAY);
        }
    }

    /// Trades a one-time token for an identity, without staying connected.
    pub async fn pair(&self, auth: Auth) -> Result<(), String> {
        let (mut socket, ack) = self.connect(&auth).await.map_err(|e| match e {
            Failure::Final(e) | Failure::Retry(e) => e,
        })?;
        self.connected(&ack, auth)?;
        log(format!("paired with {} as `{}`", self.server, ack.name));
        let _ = socket.close(None).await;
        Ok(())
    }

    /// Saves a new identity; what to authenticate with next time.
    fn connected(&self, ack: &HelloAck, auth: Auth) -> Result<Auth, String> {
        let saved = config::load(&self.config_path)?;
        let config = match (auth, &ack.node_token) {
            (Auth::Enroll { token }, Some(node_token)) => Config {
                identity: Identity {
                    server_url: self.server.to_string(),
                    node_id: ack.node_id.clone(),
                    node_token: node_token.clone(),
                    name: ack.name.clone(),
                },
                enrolled_with: Some(token),
            },
            (Auth::Enroll { .. }, None) => {
                return Err("the server accepted the token but sent no identity".into());
            }
            (auth, _) => match saved {
                // The node may have been renamed on the server.
                Some(mut c) if c.identity.auth() == auth && c.identity.name != ack.name => {
                    c.identity.name.clone_from(&ack.name);
                    c
                }
                _ => return Ok(auth),
            },
        };
        config::save(&self.config_path, &config)?;
        Ok(config.identity.auth())
    }

    async fn connect(&self, auth: &Auth) -> Result<(Socket, HelloAck), Failure> {
        tokio::time::timeout(CONNECT_TIMEOUT, self.handshake(auth))
            .await
            .map_err(|_| Failure::Retry("the server did not answer in time".into()))?
    }

    async fn handshake(&self, auth: &Auth) -> Result<(Socket, HelloAck), Failure> {
        let limits = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE_BYTES))
            .max_frame_size(Some(MAX_MESSAGE_BYTES));
        let tls = Connector::Rustls(Arc::new(
            crate::tls::client_config().map_err(Failure::Final)?,
        ));
        let url = socket_url(&self.server);
        let (mut socket, _) = tokio_tungstenite::connect_async_tls_with_config(
            url.as_str(),
            Some(limits),
            true,
            Some(tls),
        )
        .await
        .map_err(|e| Failure::Retry(format!("cannot connect to {}: {e}", self.server)))?;
        let hello = ControlMessage::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            auth: auth.clone(),
            info: self.info(),
        });
        let lost = |e: &dyn std::fmt::Display| Failure::Retry(format!("handshake: {e}"));
        socket
            .send(Message::text(hello.encode()))
            .await
            .map_err(|e| lost(&e))?;
        loop {
            let text = match socket.next().await {
                Some(Ok(Message::Text(t))) => t,
                Some(Ok(Message::Close(_))) | None => {
                    return Err(lost(&"the server closed the connection"));
                }
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Err(lost(&e)),
            };
            let Incoming::Known(m) = ControlMessage::decode(&text) else {
                return Err(Failure::Final("the server speaks another protocol".into()));
            };
            match *m {
                ControlMessage::HelloAck(ack) => return Ok((socket, ack)),
                ControlMessage::HelloReject(r) => {
                    let m = format!("the server refused the connection: {}", r.message);
                    return Err(match r.code {
                        RejectCode::Unauthorized | RejectCode::Incompatible => Failure::Final(m),
                        RejectCode::Unavailable => Failure::Retry(m),
                    });
                }
                _ => return Err(lost(&"unexpected message")),
            }
        }
    }

    fn info(&self) -> NodeInfo {
        NodeInfo {
            name: self.name.clone(),
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            capabilities: self.policy.capabilities(),
            declared_roots: self.policy.declared(),
            default_path: Some(display(self.policy.default_root())),
            read_only: self.policy.read_only,
            server_url: self.server.as_str().trim_end_matches('/').to_string(),
        }
    }
}

/// Between half of `d` and all of it, so that nodes do not all return at once.
fn jitter(d: Duration) -> Duration {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |t| t.subsec_nanos());
    d / 2 + (d / 2).mul_f64(f64::from(nanos % 1000) / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_urls() {
        let ws = |s: &str| socket_url(&server_url(s).unwrap()).to_string();
        assert_eq!(ws("https://a.b"), "wss://a.b/api/nodes/ws");
        assert_eq!(ws(" http://a:1/x?q#f "), "ws://a:1/x/api/nodes/ws");
        for bad in ["a.b", "ftp://a", "https://u:p@a"] {
            assert!(server_url(bad).is_err(), "{bad}");
        }
        assert!(is_exposed(&server_url("http://10.0.0.1").unwrap()));
        assert!(!is_exposed(&server_url("http://127.0.0.1:1").unwrap()));
        assert!(!is_exposed(&server_url("https://a.b").unwrap()));
    }

    #[test]
    fn delays_stay_in_range() {
        let d = jitter(Duration::from_secs(60));
        assert!((30..=60).contains(&d.as_secs()));
    }
}
