use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use serde::de::DeserializeOwned;

use super::{Mux, StreamHandle};
use crate::{Capability, ErrorCode, NodeInfo, RemoteError, RpcCall, StreamOpen};

/// How long an RPC may take. File contents, commands and git are streams with their own limits.
pub const RPC_TIMEOUT: Duration = Duration::from_secs(60);

/// How long the node may take to open a file or start a process.
const OPEN_TIMEOUT: Duration = Duration::from_secs(30);

/// `latency` before the first pong.
const UNKNOWN: u32 = u32::MAX;

/// One live connection of a node, on the server.
#[derive(Debug)]
pub struct NodeConn {
    pub mux: Mux,
    pub info: NodeInfo,
    pub since: SystemTime,
    latency_ms: AtomicU32,
}

impl NodeConn {
    pub fn new(mux: Mux, info: NodeInfo) -> Self {
        Self {
            mux,
            info,
            since: SystemTime::now(),
            latency_ms: AtomicU32::new(UNKNOWN),
        }
    }

    /// Round trip of the last heartbeat.
    pub fn latency_ms(&self) -> Option<u32> {
        Some(self.latency_ms.load(Ordering::Relaxed)).filter(|v| *v != UNKNOWN)
    }

    pub fn set_latency(&self, d: Duration) {
        let ms = u32::try_from(d.as_millis()).unwrap_or(UNKNOWN - 1);
        self.latency_ms.store(ms, Ordering::Relaxed);
    }
}

/// A node as the rest of the server knows it. The handle outlives connections, so a session's
/// tools work again as soon as the node is back.
#[derive(Debug)]
pub struct NodeHandle {
    pub id: String,
    name: RwLock<String>,
    conn: RwLock<Option<Arc<NodeConn>>>,
}

impl NodeHandle {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: RwLock::new(name.into()),
            conn: RwLock::new(None),
        }
    }

    pub fn name(&self) -> String {
        self.name.read().expect("node name").clone()
    }

    pub fn set_name(&self, name: impl Into<String>) {
        *self.name.write().expect("node name") = name.into();
    }

    /// Makes `conn` the active connection; the previous one.
    pub fn attach(&self, conn: Arc<NodeConn>) -> Option<Arc<NodeConn>> {
        self.conn.write().expect("node connection").replace(conn)
    }

    /// Forgets `conn` unless another one replaced it; whether it was active.
    pub fn detach(&self, conn: &Arc<NodeConn>) -> bool {
        let mut cur = self.conn.write().expect("node connection");
        if cur.as_ref().is_some_and(|c| Arc::ptr_eq(c, conn)) {
            *cur = None;
            return true;
        }
        false
    }

    /// Forgets and returns whatever connection there is.
    pub fn take(&self) -> Option<Arc<NodeConn>> {
        self.conn.write().expect("node connection").take()
    }

    pub fn online(&self) -> Option<Arc<NodeConn>> {
        let conn = self.conn.read().expect("node connection").clone();
        conn.filter(|c| !c.mux.is_closed())
    }

    /// The active connection, or an error that names the node.
    pub fn conn(&self) -> Result<Arc<NodeConn>, RemoteError> {
        self.online().ok_or_else(|| {
            RemoteError::new(
                ErrorCode::Offline,
                format!(
                    "remote node `{}` is offline; start `oort-node connect` on that machine",
                    self.name()
                ),
            )
        })
    }

    /// Whether the node is online and can do `c`.
    pub fn can(&self, c: Capability) -> bool {
        self.online().is_some_and(|n| n.info.capabilities.has(c))
    }

    /// The active connection if the node can do `c`.
    pub fn require(&self, c: Capability) -> Result<Arc<NodeConn>, RemoteError> {
        let conn = self.conn()?;
        if conn.info.capabilities.has(c) {
            return Ok(conn);
        }
        let why = if conn.info.read_only {
            " (it runs with --read-only)"
        } else {
            ""
        };
        Err(RemoteError::new(
            ErrorCode::Unsupported,
            format!("remote node `{}` does not offer `{c}`{why}", self.name()),
        ))
    }

    fn timed_out(&self, after: Duration) -> RemoteError {
        RemoteError::failed(format!(
            "remote node `{}` did not answer within {}s",
            self.name(),
            after.as_secs()
        ))
    }

    pub async fn call<T: DeserializeOwned>(&self, call: RpcCall) -> Result<T, RemoteError> {
        let conn = self.conn()?;
        tokio::time::timeout(RPC_TIMEOUT, conn.mux.call(call))
            .await
            .map_err(|_| self.timed_out(RPC_TIMEOUT))?
    }

    pub async fn open(&self, open: StreamOpen) -> Result<StreamHandle, RemoteError> {
        let conn = self.conn()?;
        tokio::time::timeout(OPEN_TIMEOUT, conn.mux.open(open))
            .await
            .map_err(|_| self.timed_out(OPEN_TIMEOUT))?
    }
}
