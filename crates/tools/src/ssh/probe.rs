use std::collections::HashMap;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::process::Command;

use super::*;

// ----- diagnostics ---------------------------------------------------------------------------

/// What went wrong with a connection, from `ssh`'s stderr.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SshDiagnosis {
    /// `host_key_mismatch`, `host_key_unknown`, `auth_failed`, `unreachable`, `other`.
    pub kind: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received_fingerprint: Option<String>,
}

impl SshDiagnosis {
    pub fn from_stderr(stderr: &str) -> Self {
        let has = |s: &str| stderr.contains(s);
        let first_line = stderr
            .lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty() && !l.starts_with('@'))
            .unwrap_or("connection failed")
            .to_string();
        let fingerprint = stderr
            .split_whitespace()
            .find(|w| w.starts_with("SHA256:"))
            .map(|w| w.trim_end_matches('.').to_string());
        let (kind, message) = if has("REMOTE HOST IDENTIFICATION HAS CHANGED")
            || has("Host key for") && has("has changed")
        {
            (
                "host_key_mismatch",
                "the remote host key changed (StrictHostKeyChecking blocked the connection)"
                    .to_string(),
            )
        } else if has("Host key verification failed") || has("No ") && has("host key is known") {
            (
                "host_key_unknown",
                "the host key is not in known_hosts and strict checking is on".to_string(),
            )
        } else if has("Permission denied") || has("Too many authentication failures") {
            ("auth_failed", first_line)
        } else if has("Could not resolve hostname")
            || has("Connection refused")
            || has("timed out")
            || has("No route to host")
            || has("Network is unreachable")
            || has("Connection closed by")
        {
            ("unreachable", first_line)
        } else {
            ("other", first_line)
        };
        Self {
            kind,
            message,
            received_fingerprint: (kind == "host_key_mismatch")
                .then_some(fingerprint)
                .flatten(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteTool {
    pub name: String,
    pub version: String,
}

/// Result of `POST /api/ssh/hosts/{id}/test`.
#[derive(Debug, Clone, Serialize)]
pub struct ProbeReport {
    pub ok: bool,
    /// Full connect + probe (includes the handshake when no master was open).
    pub connect_ms: u64,
    /// Round trip of a trivial command over the multiplexed connection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rtt_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    pub tools: Vec<RemoteTool>,
    /// Whether the host's default path exists (`None` without one).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_path_exists: Option<bool>,
    /// The `known_hosts` entry of the resolved host (`ED25519 SHA256:…`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub known_host_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<SshDiagnosis>,
    /// Fix-it command for the error (`ssh-keygen -R …`, `ssh-add …`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint_command: Option<String>,
    /// Hostname and port the alias resolves to (`ssh -G`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved: Option<String>,
}

/// `ssh -G`: the effective configuration of `target` (lowercased keys).
pub async fn effective_config(target: &SshTarget) -> HashMap<String, String> {
    let mut cmd = Command::new("ssh");
    cmd.arg("-G")
        .args(target.options())
        .arg("--")
        .arg(target.host.trim())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(5), cmd.output()).await else {
        return HashMap::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(k, v)| (k.to_ascii_lowercase(), v.to_string()))
        .collect()
}

/// `known_hosts` lookup name for a host and port.
pub(super) fn known_hosts_name(host: &str, port: &str) -> String {
    if port == "22" || port.is_empty() {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

/// The fingerprint `ssh-keygen -l -F` reports for `name` (`ED25519 SHA256:…`).
pub(super) async fn known_host_key(name: &str) -> Option<String> {
    let mut cmd = Command::new("ssh-keygen");
    cmd.args(["-l", "-F", name])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(5), cmd.output())
        .await
        .ok()?
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // Prefer ed25519, then whatever comes first.
    let mut best: Option<String> = None;
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let fp = line.split_whitespace().find(|w| w.starts_with("SHA256:"))?;
        let kind = line
            .rsplit_once('(')
            .map(|(_, k)| k.trim_end_matches(')').to_string())
            .or_else(|| {
                line.split_whitespace()
                    .find(|w| w.starts_with("ssh-") || w.starts_with("ecdsa"))
                    .map(str::to_string)
            })
            .unwrap_or_default();
        let entry = format!("{kind} {fp}").trim().to_string();
        if kind.eq_ignore_ascii_case("ED25519") {
            return Some(entry);
        }
        best.get_or_insert(entry);
    }
    best
}

/// Connects (opening the master), checks the remote shell and tools, and measures latency.
pub async fn probe(target: &SshTarget, default_path: Option<&str>) -> ProbeReport {
    let cfg = effective_config(target).await;
    let hostname = cfg
        .get("hostname")
        .cloned()
        .unwrap_or_else(|| target.host.clone());
    let port = cfg.get("port").cloned().unwrap_or_else(|| "22".into());
    let user = cfg.get("user").cloned();
    let resolved = Some(match &user {
        Some(u) => format!("{u}@{hostname}:{port}"),
        None => format!("{hostname}:{port}"),
    });
    let kh_name = known_hosts_name(&hostname, &port);
    let known = known_host_key(&kh_name).await;
    let mut report = ProbeReport {
        ok: false,
        connect_ms: 0,
        rtt_ms: None,
        os: None,
        tools: Vec::new(),
        default_path_exists: None,
        known_host_key: known,
        error: None,
        hint_command: None,
        resolved,
    };
    if let Err(e) = target.validate() {
        report.error = Some(SshDiagnosis {
            kind: "other",
            message: e,
            received_fingerprint: None,
        });
        return report;
    }
    let started = Instant::now();
    let mut cmd = target.command(&remote_sh(PROBE, &[default_path.unwrap_or("")]));
    let out = match tokio::time::timeout(Duration::from_secs(25), cmd.output()).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => {
            report.error = Some(SshDiagnosis {
                kind: "other",
                message: format!("could not run ssh: {e}"),
                received_fingerprint: None,
            });
            return report;
        }
        Err(_) => {
            report.error = Some(SshDiagnosis {
                kind: "unreachable",
                message: "connection timed out after 25s".into(),
                received_fingerprint: None,
            });
            return report;
        }
    };
    report.connect_ms = started.elapsed().as_millis() as u64;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !stdout.starts_with("oort-probe-ok") {
        let diag = SshDiagnosis::from_stderr(&String::from_utf8_lossy(&out.stderr));
        report.hint_command = match diag.kind {
            "host_key_mismatch" => Some(format!("ssh-keygen -R {}", sh_quote_min(&kh_name))),
            "host_key_unknown" => Some(format!("ssh {}", target.host.trim())),
            "auth_failed" => Some(match target.identity_file.as_deref() {
                Some(f) if !f.is_empty() => format!("ssh-add {f} && ssh-add -l"),
                _ => "ssh-add && ssh-add -l".into(),
            }),
            _ => None,
        };
        report.error = Some(diag);
        return report;
    }
    report.ok = true;
    for line in stdout.lines() {
        if let Some(os) = line.strip_prefix("os ") {
            report.os = Some(os.trim().to_string()).filter(|s| !s.is_empty());
        } else if let Some(rest) = line.strip_prefix("tool ") {
            let (name, version) = rest.split_once(' ').unwrap_or((rest, ""));
            report.tools.push(RemoteTool {
                name: name.to_string(),
                version: version.trim().to_string(),
            });
        } else if let Some(p) = line.strip_prefix("path ") {
            report.default_path_exists = Some(p.trim() == "ok");
        }
    }
    let t = Instant::now();
    if target
        .exec("true", &[], None, Duration::from_secs(10))
        .await
        .is_ok()
    {
        report.rtt_ms = Some(t.elapsed().as_millis() as u64);
    }
    report
}

/// Quotes only when needed (for copy-paste hints).
pub(super) fn sh_quote_min(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_.:@/".contains(c))
    {
        s.to_string()
    } else {
        sh_quote(s)
    }
}

// ----- ~/.ssh/config import ------------------------------------------------------------------

/// One non-wildcard `Host` entry of `~/.ssh/config`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ConfigHost {
    pub alias: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_jump: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
}

/// Parses `Host` blocks (wildcard and negated patterns are skipped; `Match` ends a block).
pub fn parse_ssh_config(text: &str) -> Vec<ConfigHost> {
    let mut out: Vec<ConfigHost> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((k, v)) => (
                k.to_ascii_lowercase(),
                v.trim().trim_start_matches('=').trim(),
            ),
            None => continue,
        };
        let value = value.trim_matches('"');
        match key.as_str() {
            "host" => {
                current.clear();
                for alias in value.split_whitespace() {
                    if alias.contains(['*', '?', '!']) {
                        continue;
                    }
                    if out.iter().any(|h| h.alias == alias) {
                        continue;
                    }
                    out.push(ConfigHost {
                        alias: alias.to_string(),
                        ..Default::default()
                    });
                    current.push(out.len() - 1);
                }
            }
            "match" => current.clear(),
            _ => {
                for &i in &current {
                    let h = &mut out[i];
                    match key.as_str() {
                        "hostname" => {
                            h.hostname.get_or_insert_with(|| value.to_string());
                        }
                        "user" => {
                            h.user.get_or_insert_with(|| value.to_string());
                        }
                        "port" => {
                            if h.port.is_none() {
                                h.port = value.parse().ok();
                            }
                        }
                        "proxyjump" => {
                            h.proxy_jump.get_or_insert_with(|| value.to_string());
                        }
                        "identityfile" => {
                            h.identity_file.get_or_insert_with(|| value.to_string());
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    out
}

/// Hosts of the current user's `~/.ssh/config` (empty when there is none).
pub fn config_hosts() -> Vec<ConfigHost> {
    let Some(path) = home().map(|h| h.join(".ssh/config")) else {
        return Vec::new();
    };
    std::fs::read_to_string(path)
        .map(|t| parse_ssh_config(&t))
        .unwrap_or_default()
}

// ----- remote directory browser --------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct RemoteDirEntry {
    pub name: String,
    pub path: String,
    pub is_git_repo: bool,
    pub is_hidden: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteDirListing {
    pub current_path: String,
    pub parent_path: Option<String>,
    pub home_dir: Option<String>,
    pub exists: bool,
    pub is_dir: bool,
    pub readable: bool,
    pub truncated: bool,
    pub entries: Vec<RemoteDirEntry>,
}

pub(super) fn remote_parent(p: &str) -> Option<String> {
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return None;
    }
    match t.rsplit_once('/') {
        Some(("", _)) => Some("/".into()),
        Some((parent, _)) => Some(parent.to_string()),
        None => None,
    }
}

pub(super) fn remote_join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// Lists the sub-directories of `path` on the host (`~` / empty = home).
pub async fn list_dirs(
    target: &SshTarget,
    path: &str,
    include_hidden: bool,
    prefix: &str,
    max_entries: usize,
) -> Result<RemoteDirListing, ToolError> {
    target.validate().map_err(ToolError::InvalidArguments)?;
    let out = target.exec_ok(LIST_DIRS, &[path.trim()], None).await?;
    let text = String::from_utf8_lossy(&out);
    let mut lines = text.lines();
    let home_dir = lines.next().map(str::to_string).filter(|s| !s.is_empty());
    let status = lines.next().unwrap_or("missing");
    let current = lines.next().unwrap_or(path).to_string();
    let prefix = prefix.to_lowercase();
    let mut names: Vec<(String, bool)> = if status == "ok" {
        lines
            .filter_map(|l| l.split_once(' '))
            .map(|(g, name)| (name.to_string(), g == "1"))
            .filter(|(n, _)| include_hidden || !n.starts_with('.'))
            .filter(|(n, _)| n.to_lowercase().starts_with(&prefix))
            .collect()
    } else {
        Vec::new()
    };
    names.sort_by_key(|(n, _)| n.to_lowercase());
    let truncated = names.len() > max_entries;
    names.truncate(max_entries);
    Ok(RemoteDirListing {
        parent_path: remote_parent(&current),
        home_dir,
        exists: status != "missing",
        is_dir: status == "ok" || status == "unreadable",
        readable: status == "ok",
        truncated,
        entries: names
            .into_iter()
            .map(|(name, git)| RemoteDirEntry {
                path: remote_join(&current, &name),
                is_hidden: name.starts_with('.'),
                is_git_repo: git,
                name,
            })
            .collect(),
        current_path: current,
    })
}
