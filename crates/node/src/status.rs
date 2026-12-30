//! What `oort-node status` shows: the saved identity and what a running node last reported.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config;

/// A running node refreshes its report at least this often.
const FRESH: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Status {
    pub pid: u32,
    pub state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub roots: Vec<String>,
    /// Unix seconds when `state` began.
    pub since: u64,
    pub updated_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Connecting,
    Connected,
    Stopped,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Writes the report of this process next to the configuration; it is removed at the end.
#[derive(Debug)]
pub struct Reporter {
    path: PathBuf,
    status: Status,
}

impl Reporter {
    pub fn new(config: &Path, roots: Vec<String>) -> Self {
        Self {
            path: file(config),
            status: Status {
                pid: std::process::id(),
                state: State::Connecting,
                error: None,
                roots,
                since: now(),
                updated_at: now(),
            },
        }
    }

    pub fn set(&mut self, state: State, error: Option<String>) {
        if self.status.state != state {
            self.status.since = now();
        }
        self.status.state = state;
        self.status.error = error;
        self.touch();
    }

    pub fn touch(&mut self) {
        self.status.updated_at = now();
        // Only informational: a read-only home directory must not stop the node.
        let _ = config::write_private(&self.path, &self.status);
    }
}

impl Drop for Reporter {
    fn drop(&mut self) {
        // Another node may have taken over, with a report of its own.
        if read(&self.path).is_some_and(|s| s.pid == self.status.pid) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn read(path: &Path) -> Option<Status> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn file(config: &Path) -> PathBuf {
    config.with_extension("status.json")
}

/// What a node running with this configuration last reported.
pub fn running(config: &Path) -> Option<Status> {
    read(&file(config)).filter(|s: &Status| now().saturating_sub(s.updated_at) <= FRESH.as_secs())
}

pub fn print(config: &Path) -> Result<(), String> {
    let Some(saved) = config::load(config)? else {
        println!("Not paired with a server yet ({}).", config.display());
        return Ok(());
    };
    println!("server:  {}", saved.identity.server_url);
    println!("name:    {}", saved.identity.name);
    println!("id:      {}", saved.identity.node_id);
    let service = match crate::service::options(config)? {
        Some(_) => "installed",
        None => "not installed",
    };
    println!("service: {service}");
    let Some(s) = running(config) else {
        println!("status:  not running");
        return Ok(());
    };
    let state = match s.state {
        State::Connected => "connected",
        State::Connecting => "connecting",
        State::Stopped => "stopped",
    };
    let secs = now().saturating_sub(s.since);
    println!("status:  {state} for {} (pid {})", ago(secs), s.pid);
    if let Some(e) = s.error {
        println!("error:   {e}");
    }
    for r in s.roots {
        println!("root:    {r}");
    }
    Ok(())
}

fn ago(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86400 => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
        _ => format!("{}d {}h", secs / 86400, secs % 86400 / 3600),
    }
}
