//! From a stored [`AcpAgentRecord`] to something to connect to: interpolated environment and
//! headers, SSH wrapping, the optional command sandbox, and the MCP servers to forward.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oort_acp::protocol::{EnvVariable, HttpHeader, McpServer, McpServerHttp, McpServerStdio};
use oort_acp::{ProcessSpec, RemoteSpec, StdioSpec, TransportSpec, interpolate, is_reference};
use oort_agent::{McpAuth, McpTransportKind};
use oort_storage::acp::{AcpAgentInput, AcpAgentRecord, AcpTransport, ForwardMcp};

use crate::api::ApiError;
use crate::registry::Registry;

fn host_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn expand(v: &str) -> String {
    interpolate(v, host_env)
}

fn expand_map(map: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    map.iter().map(|(k, v)| (k.clone(), expand(v))).collect()
}

/// `command args…` as one shell line for the remote side of an SSH transport.
fn remote_command(
    command: &str,
    args: &[String],
    env: &BTreeMap<String, String>,
    cwd: Option<&str>,
) -> String {
    use oort_tools::ssh::sh_quote;
    let mut line = String::new();
    if let Some(dir) = cwd {
        line.push_str(&format!("cd {} 2>/dev/null; ", sh_quote(dir)));
    }
    line.push_str("exec ");
    if !env.is_empty() {
        line.push_str("env ");
        for (k, v) in env {
            line.push_str(&sh_quote(&format!("{k}={v}")));
            line.push(' ');
        }
    }
    line.push_str(&sh_quote(command));
    for a in args {
        line.push(' ');
        line.push_str(&sh_quote(a));
    }
    line
}

/// Where the agent works: the session's directory, else the agent's `cwd_override`.
pub fn working_dir(rec: &AcpAgentRecord, session_cwd: Option<&str>) -> Option<String> {
    let fallback = match &rec.transport {
        AcpTransport::Stdio { cwd_override, .. }
        | AcpTransport::Ssh { cwd_override, .. }
        | AcpTransport::Node { cwd_override, .. } => cwd_override.clone(),
        _ => None,
    };
    session_cwd
        .map(str::to_string)
        .or(fallback)
        .filter(|s| !s.trim().is_empty())
}

/// [`working_dir`], or some directory that exists on the agent's machine.
pub async fn start_dir(
    registry: &Registry,
    rec: &AcpAgentRecord,
    session_cwd: Option<&str>,
) -> String {
    if let Some(d) = working_dir(rec, session_cwd) {
        return d;
    }
    let dir = match &rec.transport {
        AcpTransport::Node { remote_node_id, .. } => {
            let node = registry.nodes.store().get_remote_node(remote_node_id).await;
            node.ok().and_then(|n| {
                let first = n.about.declared_roots.into_iter().next();
                n.about.default_path.or(first)
            })
        }
        _ => std::env::current_dir()
            .ok()
            .map(|p| p.display().to_string()),
    };
    dir.unwrap_or_else(|| "/".into())
}

/// The transport for `rec`, run in `cwd`.
pub async fn transport_spec(
    registry: &Registry,
    rec: &AcpAgentRecord,
    cwd: Option<&str>,
) -> Result<TransportSpec, ApiError> {
    Ok(match &rec.transport {
        AcpTransport::Stdio {
            command,
            args,
            env,
            inherit_env,
            env_remove,
            ..
        } => {
            let mut spec = ProcessSpec {
                command: expand(command),
                args: args.iter().map(|a| expand(a)).collect(),
                env: expand_map(env),
                inherit_env: *inherit_env,
                env_remove: env_remove.clone(),
                cwd: cwd.map(PathBuf::from),
            };
            if let Some(driver) = rec.options.sandbox_driver.as_deref() {
                spec = sandboxed(registry, spec, driver)?;
            }
            TransportSpec::Process(spec)
        }
        AcpTransport::Ssh {
            ssh_host_id,
            command,
            args,
            env,
            ..
        } => {
            let target = registry.ssh_target(ssh_host_id).await?;
            target.validate().map_err(ApiError::BadRequest)?;
            let remote = remote_command(command, args, &expand_map(env), cwd);
            let mut ssh_args = target.stdio_args(&remote);
            if let Some(port) = reverse_port(registry, rec) {
                // `-R` before the `--` that ends the options: the remote port reaches Oort.
                let at = ssh_args
                    .iter()
                    .position(|a| a == "--")
                    .unwrap_or(ssh_args.len());
                let forward = format!("127.0.0.1:{port}:127.0.0.1:{}", loopback_port(registry));
                ssh_args.splice(
                    at..at,
                    [
                        "-o".to_string(),
                        "ExitOnForwardFailure=no".to_string(),
                        "-R".to_string(),
                        forward,
                    ],
                );
            }
            TransportSpec::Process(ProcessSpec {
                command: "ssh".into(),
                args: ssh_args,
                inherit_env: true,
                ..Default::default()
            })
        }
        AcpTransport::Node {
            remote_node_id,
            command,
            args,
            env,
            ..
        } => TransportSpec::Node(StdioSpec {
            node: registry.nodes.get(remote_node_id).await?,
            cwd: match cwd {
                Some(d) => d.to_string(),
                None => start_dir(registry, rec, None).await,
            },
            command: expand(command),
            args: args.iter().map(|a| expand(a)).collect(),
            env: expand_map(env),
        }),
        AcpTransport::Http {
            url,
            headers,
            tls_insecure_skip_verify,
        } => TransportSpec::Http(RemoteSpec {
            url: expand(url),
            headers: expand_map(headers),
            tls_insecure_skip_verify: *tls_insecure_skip_verify,
        }),
        AcpTransport::Ws {
            url,
            headers,
            tls_insecure_skip_verify,
        } => TransportSpec::WebSocket(RemoteSpec {
            url: expand(url),
            headers: expand_map(headers),
            tls_insecure_skip_verify: *tls_insecure_skip_verify,
        }),
    })
}

/// Wraps a local agent in the command sandbox (#103): the working directory and the temp
/// directory are writable, the network is open (agents call their model APIs).
fn sandboxed(
    registry: &Registry,
    spec: ProcessSpec,
    driver: &str,
) -> Result<ProcessSpec, ApiError> {
    let kind: oort_sandbox::DriverKind = serde_json::from_value(serde_json::json!(driver))
        .map_err(|_| ApiError::BadRequest(format!("unknown sandbox driver `{driver}`")))?;
    let settings = registry.sandbox.current().settings.clone();
    let cwd = spec
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let home = oort_sandbox::policy::home_dir();
    let mut writable = vec![cwd.clone(), std::env::temp_dir()];
    writable.extend(
        settings
            .extra_writable
            .iter()
            .map(|p| oort_sandbox::policy::expand_home(p, home.as_deref())),
    );
    let policy = oort_sandbox::SandboxPolicy {
        writable_roots: writable,
        deny_read: oort_sandbox::policy::default_deny_read(home.as_deref()),
        network: oort_sandbox::NetworkMode::Full,
        ..Default::default()
    }
    .normalized();
    let driver = oort_sandbox::make_driver(kind, &settings);
    let wrapped = driver
        .wrap(
            &oort_sandbox::CommandSpec {
                program: spec.command.clone(),
                args: spec.args.clone(),
                cwd,
                env: spec.env.clone(),
            },
            &policy,
        )
        .map_err(|e| {
            ApiError::BadRequest(format!("sandbox `{driver}`: {e}", driver = driver.id()))
        })?;
    // The wrapper's temporary files (profiles) must outlive the child; they are small, so they
    // are kept for the life of the server.
    std::mem::forget(wrapped.guards);
    Ok(ProcessSpec {
        command: wrapped.spec.program,
        args: wrapped.spec.args,
        env: wrapped.spec.env,
        cwd: Some(wrapped.spec.cwd),
        ..spec
    })
}

/// The Oort MCP servers passed in `session/new.mcpServers`. OAuth servers are never forwarded:
/// Oort does not hand its tokens to other programs.
/// The `mcp-relay` binary, when `rec` runs as a local process that can start it. Remote
/// agents (SSH, WebSocket, HTTP) would look for it on their own machine, so they get none.
/// What Oort offers the agent in `initialize` (`terminal/*`, `fs/*`). An agent on a remote node
/// uses its own: Oort's would act on the server's machine.
pub fn offer(rec: &AcpAgentRecord) -> oort_acp::ClientOffer {
    let here = !matches!(rec.transport, AcpTransport::Node { .. });
    oort_acp::ClientOffer {
        terminal: here && rec.options.delegate_terminal,
        fs: here && rec.options.delegate_fs,
    }
}

/// Oort's address as the agent reaches it, for the internal MCP bridge.
pub fn bridge_base(registry: &Registry, rec: &AcpAgentRecord) -> String {
    if let AcpTransport::Node { remote_node_id, .. } = &rec.transport
        && let Some(conn) = registry.nodes.connection(remote_node_id)
    {
        return conn.info.server_url.clone();
    }
    // An SSH agent with a reverse tunnel reaches Oort through its own loopback.
    match reverse_port(registry, rec) {
        Some(port) => format!("http://127.0.0.1:{port}"),
        None => registry.loopback_url.clone(),
    }
}

/// Oort's own HTTP port (from its loopback URL).
pub fn loopback_port(registry: &Registry) -> u16 {
    url::Url::parse(&registry.loopback_url)
        .ok()
        .and_then(|u| u.port_or_known_default())
        .unwrap_or(3000)
}

/// The remote port forwarded to Oort (`ssh -R`) for an SSH agent that reaches the internal MCP
/// bridge that way, if this agent does.
pub fn reverse_port(registry: &Registry, rec: &AcpAgentRecord) -> Option<u16> {
    (matches!(rec.transport, AcpTransport::Ssh { .. })
        && rec.options.ssh_reverse_mcp
        && rec.options.expose_oort_internal_mcp)
        .then(|| {
            rec.options
                .ssh_reverse_port
                .filter(|p| *p != 0)
                .unwrap_or_else(|| loopback_port(registry))
        })
}

pub fn relay_command<'a>(registry: &'a Registry, rec: &AcpAgentRecord) -> Option<&'a Path> {
    match rec.transport {
        AcpTransport::Stdio { .. } => registry.mcp_relay.as_deref(),
        _ => None,
    }
}

/// The Oort MCP servers an external agent gets (`None`: all of them). `selected` means the ticked
/// ones plus those of active plugins: a plugin's tools come with it.
pub(crate) fn forwarded_ids(registry: &Registry, rec: &AcpAgentRecord) -> Option<Vec<String>> {
    match rec.options.forward_mcp {
        ForwardMcp::None => Some(vec![]),
        ForwardMcp::All => None,
        ForwardMcp::Selected => {
            let mut ids = rec.options.forward_mcp_ids.clone();
            for id in registry.plugins.active_mcp_ids() {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            Some(ids)
        }
    }
}

pub async fn forwarded_mcp(
    registry: &Registry,
    rec: &AcpAgentRecord,
    http_ok: bool,
) -> Result<Vec<McpServer>, ApiError> {
    let wanted = forwarded_ids(registry, rec);
    if wanted.as_ref().is_some_and(Vec::is_empty) {
        return Ok(vec![]);
    }
    let wanted = wanted.as_ref();
    let mut out = Vec::new();
    for s in registry.config.list_mcp_servers().await? {
        if !s.is_enabled || wanted.is_some_and(|ids| !ids.contains(&s.id)) {
            continue;
        }
        let resolve = |v: &String| oort_agent::secret::resolve(v).unwrap_or_default();
        match s.transport {
            McpTransportKind::Stdio => {
                let Some(command) = s.command.clone() else {
                    continue;
                };
                let env: BTreeMap<String, String> =
                    s.env.iter().map(|(k, v)| (k.clone(), resolve(v))).collect();
                out.push(McpServer::Stdio(
                    McpServerStdio::new(s.name.clone(), command)
                        .args(s.args.clone())
                        .env(
                            env.into_iter()
                                .map(|(k, v)| EnvVariable::new(k, v))
                                .collect(),
                        ),
                ));
            }
            McpTransportKind::StreamableHttp => {
                let relay = relay_command(registry, rec);
                if !http_ok && relay.is_none() {
                    continue;
                }
                let Some(url) = s.url.clone() else { continue };
                let mut headers: BTreeMap<String, String> = s
                    .headers
                    .iter()
                    .map(|(k, v)| (k.clone(), resolve(v)))
                    .collect();
                match &s.auth {
                    McpAuth::None => {}
                    McpAuth::Bearer { token } => {
                        headers
                            .insert("Authorization".into(), format!("Bearer {}", resolve(token)));
                    }
                    McpAuth::OAuth { .. } => continue,
                }
                out.push(match relay {
                    // An agent without HTTP MCP gets the server through the stdio relay (#124).
                    Some(command) if !http_ok => {
                        crate::mcp_relay::stdio_server(command, &s.name, &url, &headers)
                    }
                    _ => McpServer::Http(
                        McpServerHttp::new(s.name.clone(), url).headers(
                            headers
                                .into_iter()
                                .map(|(k, v)| HttpHeader::new(k, v))
                                .collect(),
                        ),
                    ),
                });
            }
        }
    }
    Ok(out)
}

// ----- API views -------------------------------------------------------------------------------

fn mask_value(v: &str) -> String {
    if is_reference(v) {
        v.to_string()
    } else {
        oort_agent::secret::mask(v)
    }
}

/// Environment values and headers as the API shows them: references (`${NAME}`, `env:NAME`)
/// as written, literal values of sensitive names masked.
fn mask_map(map: &BTreeMap<String, String>, all: bool) -> BTreeMap<String, String> {
    map.iter()
        .map(|(k, v)| {
            let shown = if all || oort_agent::secret::is_sensitive_name(k) {
                mask_value(v)
            } else {
                v.clone()
            };
            (k.clone(), shown)
        })
        .collect()
}

pub fn masked(mut rec: AcpAgentRecord) -> AcpAgentRecord {
    match &mut rec.transport {
        AcpTransport::Stdio { env, .. }
        | AcpTransport::Ssh { env, .. }
        | AcpTransport::Node { env, .. } => *env = mask_map(env, false),
        AcpTransport::Http { headers, .. } | AcpTransport::Ws { headers, .. } => {
            *headers = mask_map(headers, true);
        }
    }
    rec
}

/// Update semantics: a masked or empty value sent back keeps the stored one.
fn merge_map(
    current: &BTreeMap<String, String>,
    incoming: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    incoming
        .iter()
        .map(|(k, v)| {
            let kept = oort_agent::secret::merge(current.get(k).map(String::as_str), Some(v))
                .unwrap_or_default();
            (k.clone(), kept)
        })
        .collect()
}

/// The values of a transport that can be secret, by the kind of place they go to.
fn secrets(t: &AcpTransport) -> (bool, &BTreeMap<String, String>) {
    match t {
        AcpTransport::Stdio { env, .. }
        | AcpTransport::Ssh { env, .. }
        | AcpTransport::Node { env, .. } => (true, env),
        AcpTransport::Http { headers, .. } | AcpTransport::Ws { headers, .. } => (false, headers),
    }
}

pub fn merge_secrets(current: &AcpAgentRecord, mut input: AcpAgentInput) -> AcpAgentInput {
    let (old, new) = (secrets(&current.transport), secrets(&input.transport));
    if old.0 != new.0 {
        return input;
    }
    let merged = merge_map(old.1, new.1);
    match &mut input.transport {
        AcpTransport::Stdio { env, .. }
        | AcpTransport::Ssh { env, .. }
        | AcpTransport::Node { env, .. } => *env = merged,
        AcpTransport::Http { headers, .. } | AcpTransport::Ws { headers, .. } => *headers = merged,
    }
    input
}

/// Trims and validates an agent definition.
pub fn clean(mut input: AcpAgentInput) -> Result<AcpAgentInput, ApiError> {
    input.name = input.name.trim().to_string();
    if input.name.is_empty() || input.name.chars().count() > 64 {
        return Err(ApiError::BadRequest(
            "agent name must be 1 to 64 characters".into(),
        ));
    }
    let bad_url = |url: &str, schemes: &[&str]| -> Result<(), ApiError> {
        let expanded = expand(url);
        let parsed = url::Url::parse(&expanded)
            .map_err(|e| ApiError::BadRequest(format!("invalid url `{url}`: {e}")))?;
        if !schemes.contains(&parsed.scheme()) {
            return Err(ApiError::BadRequest(format!(
                "url must use {}",
                schemes.join(" or ")
            )));
        }
        Ok(())
    };
    match &mut input.transport {
        AcpTransport::Stdio { command, .. }
        | AcpTransport::Ssh { command, .. }
        | AcpTransport::Node { command, .. } => {
            *command = command.trim().to_string();
            if command.is_empty() {
                return Err(ApiError::BadRequest("command must not be empty".into()));
            }
        }
        AcpTransport::Http { url, .. } => {
            *url = url.trim().to_string();
            bad_url(url, &["http", "https"])?;
        }
        AcpTransport::Ws { url, .. } => {
            *url = url.trim().to_string();
            bad_url(url, &["ws", "wss"])?;
        }
    }
    if let AcpTransport::Ssh { ssh_host_id, .. } = &input.transport
        && ssh_host_id.trim().is_empty()
    {
        return Err(ApiError::BadRequest("ssh_host_id must not be empty".into()));
    }
    if let AcpTransport::Node { remote_node_id, .. } = &input.transport
        && remote_node_id.trim().is_empty()
    {
        return Err(ApiError::BadRequest(
            "remote_node_id must not be empty".into(),
        ));
    }
    let o = &mut input.options;
    o.startup_timeout_secs = o.startup_timeout_secs.clamp(1, 600);
    o.default_mode = o.default_mode.take().filter(|m| !m.trim().is_empty());
    o.default_model = o.default_model.take().filter(|m| !m.trim().is_empty());
    o.default_thought_level = o
        .default_thought_level
        .take()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());
    o.sandbox_driver = o
        .sandbox_driver
        .take()
        .filter(|d| !d.trim().is_empty() && d != "none");
    if o.sandbox_driver.is_some() && !matches!(input.transport, AcpTransport::Stdio { .. }) {
        return Err(ApiError::BadRequest(
            "sandbox_driver applies to local stdio agents only".into(),
        ));
    }
    Ok(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_command_quotes_everything() {
        let env = [("A".to_string(), "x y".to_string())].into();
        assert_eq!(
            remote_command("codex-acp", &["--flag".into()], &env, Some("/repo dir")),
            "cd '/repo dir' 2>/dev/null; exec env 'A=x y' 'codex-acp' '--flag'"
        );
    }

    #[test]
    fn masks_literals_but_not_references() {
        let env: BTreeMap<String, String> = [
            (
                "OPENAI_API_KEY".to_string(),
                "${OPENAI_API_KEY}".to_string(),
            ),
            (
                "ANTHROPIC_API_KEY".to_string(),
                "sk-ant-1234567890abcdef".to_string(),
            ),
            (
                "HTTP_PROXY".to_string(),
                "http://127.0.0.1:7890".to_string(),
            ),
        ]
        .into();
        let m = mask_map(&env, false);
        assert_eq!(m["OPENAI_API_KEY"], "${OPENAI_API_KEY}");
        assert_ne!(m["ANTHROPIC_API_KEY"], env["ANTHROPIC_API_KEY"]);
        assert_eq!(m["HTTP_PROXY"], env["HTTP_PROXY"]);
        // Echoing the masked value back keeps the secret.
        let merged = merge_map(&env, &m);
        assert_eq!(merged, env);
    }
}
