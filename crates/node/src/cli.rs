use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use oort_node_proto::Auth;

use crate::config::{self, Config, Identity};
use crate::connection::{self, Connect};
use crate::roots::Policy;
use crate::{log, service, status};

/// Environment variable that can hold the enrollment token, so that it does not show up in the
/// process list.
pub const TOKEN_ENV: &str = "OORT_NODE_TOKEN";

#[derive(Debug, Parser)]
#[command(
    name = "oort-node",
    version,
    about = "Connects this machine to an Oort server"
)]
pub struct Cli {
    /// Where the node's identity is kept (default: ~/.config/oort-node/config.json)
    #[arg(long, global = true, value_name = "FILE")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Connect and stay connected until stopped
    Connect(ConnectArgs),
    /// Show whether a node runs here and what it is connected to
    Status,
    /// Keep the node running in the background, also after a restart of the machine
    #[command(subcommand)]
    Service(ServiceCommand),
}

#[derive(Debug, Subcommand)]
enum ServiceCommand {
    /// Pair if needed, then connect in the background from now on. Takes the options of
    /// `connect`; run it again to change them
    Install(ConnectArgs),
    /// Start it again with the same options, for example after updating oort-node
    Restart,
    /// Stop it and do not start it any more
    Uninstall,
    /// What the service manager starts
    #[command(hide = true)]
    Run,
}

#[derive(Debug, Default, Args)]
struct ConnectArgs {
    /// The Oort server, e.g. https://oort.example.com (remembered after the first time)
    #[arg(long, value_name = "URL")]
    server: Option<String>,
    /// One-time token from "Connect new machine"; only needed the first time. Also read from
    /// OORT_NODE_TOKEN
    #[arg(long)]
    token: Option<String>,
    /// Name to suggest for this machine (default: its host name)
    #[arg(long)]
    name: Option<String>,
    /// Directory the server may use; repeat it for several (default: the current directory)
    #[arg(long = "root", value_name = "DIR")]
    roots: Vec<PathBuf>,
    /// Allow reading only: no writes, no commands, no terminals
    #[arg(long)]
    read_only: bool,
    /// Allow file access and read-only git, but no commands, terminals or external agents
    #[arg(long)]
    no_exec: bool,
}

pub async fn run(cli: Cli) -> Result<(), String> {
    let path = match cli.config {
        Some(p) => p,
        None => config::default_path()?,
    };
    match cli.command {
        Command::Connect(args) => connect(path, args).await,
        Command::Status => status::print(&path),
        Command::Service(ServiceCommand::Install(args)) => install(path, args).await,
        Command::Service(ServiceCommand::Restart) => service::restart(&path).await,
        Command::Service(ServiceCommand::Uninstall) => service::uninstall(&path),
        Command::Service(ServiceCommand::Run) => run_service(path).await,
    }
}

/// A connection as the options ask for it, and what to authenticate with.
fn prepare(path: PathBuf, args: ConnectArgs) -> Result<(Connect, Auth), String> {
    let policy = Policy::new(&args.roots, args.read_only, args.no_exec)?;
    let saved = config::load(&path)?;
    let server = match args.server.as_deref() {
        Some(s) => connection::server_url(s)?,
        None => match &saved {
            Some(c) => connection::server_url(&c.identity.server_url)?,
            None => return Err("--server is required the first time".into()),
        },
    };
    let token = args
        .token
        .or_else(|| std::env::var(TOKEN_ENV).ok())
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());
    let auth = auth(saved.as_ref(), server.as_str(), token)?;
    let node = Connect {
        server,
        config_path: path,
        name: args.name.unwrap_or_else(config::host_name),
        policy,
    };
    Ok((node, auth))
}

async fn connect(path: PathBuf, args: ConnectArgs) -> Result<(), String> {
    if service::options(&path)?.is_some() {
        log(
            "warning: the installed service uses the same identity and stops now; start it again \
             afterwards with `oort-node service restart`",
        );
    }
    let (node, auth) = prepare(path, args)?;
    log(format!("serving {}", node.policy.describe()));
    tokio::select! {
        r = node.run(auth) => r,
        () = stop_signal() => {
            log("stopped");
            Ok(())
        }
    }
}

async fn install(path: PathBuf, args: ConnectArgs) -> Result<(), String> {
    let (read_only, no_exec, name) = (args.read_only, args.no_exec, args.name.clone());
    let (node, auth) = prepare(path.clone(), args)?;
    // Said here, where the user sees it, and not in a log.
    if matches!(auth, Auth::Enroll { .. }) {
        node.pair(auth).await?;
    }
    log(format!("serving {}", node.policy.describe()));
    let options = service::Options {
        roots: node.policy.declared().into_iter().map(Into::into).collect(),
        read_only,
        no_exec,
        name,
    };
    service::install(&path, &options).await
}

/// What the service manager starts. Failing makes it try again, so being turned away for good
/// ends with success.
async fn run_service(path: PathBuf) -> Result<(), String> {
    if !service::detach(&path)? {
        return Ok(());
    }
    let o = service::options(&path)?.ok_or("no service is installed")?;
    let (node, auth) = prepare(
        path.clone(),
        ConnectArgs {
            roots: o.roots,
            read_only: o.read_only,
            no_exec: o.no_exec,
            name: o.name,
            ..ConnectArgs::default()
        },
    )?;
    log(format!("serving {}", node.policy.describe()));
    tokio::select! {
        r = node.run(auth) => if let Err(e) = r {
            log(format!("{e}; not trying again"));
        },
        () = stop_signal() => log("stopped"),
        () = service::stop_requested(&path) => log("stopped"),
    }
    Ok(())
}

/// The saved identity, or an enrollment. Running the copied command again must keep working, so
/// a token that already produced the saved identity is not used a second time.
fn auth(saved: Option<&Config>, server: &str, token: Option<String>) -> Result<Auth, String> {
    let saved = saved.filter(|c| c.identity.server_url == server);
    match (saved, token) {
        (Some(c), Some(t)) if c.enrolled_with.as_deref() != Some(t.as_str()) => {
            Ok(Auth::Enroll { token: t })
        }
        (Some(Config { identity: i, .. }), _) => Ok(i.auth()),
        (None, Some(token)) => Ok(Auth::Enroll { token }),
        (None, None) => Err(format!(
            "this machine is not paired with {server} yet; pass the --token shown by \
             \"Connect new machine\" there"
        )),
    }
}

impl Identity {
    pub fn auth(&self) -> Auth {
        Auth::Node {
            node_id: self.node_id.clone(),
            token: self.node_token.clone(),
        }
    }
}

async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(with: &str) -> Config {
        Config {
            identity: Identity {
                server_url: "https://a/".into(),
                node_id: "n".into(),
                node_token: "secret".into(),
                name: "box".into(),
            },
            enrolled_with: Some(with.into()),
        }
    }

    #[test]
    fn a_used_enrollment_token_falls_back_to_the_identity() {
        let c = saved("t1");
        let enroll = |t: &str| Auth::Enroll { token: t.into() };
        let own = c.identity.auth();
        let go = |s: &str, t: Option<&str>| auth(Some(&c), s, t.map(str::to_string));
        assert_eq!(go("https://a/", None).unwrap(), own);
        assert_eq!(go("https://a/", Some("t1")).unwrap(), own);
        assert_eq!(go("https://a/", Some("t2")).unwrap(), enroll("t2"));
        assert_eq!(go("https://b/", Some("t1")).unwrap(), enroll("t1"));
        assert!(go("https://b/", None).is_err());
        assert!(auth(None, "https://a/", None).is_err());
    }

    #[test]
    fn the_command_line_parses() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
        let c = Cli::parse_from([
            "oort-node",
            "connect",
            "--server",
            "https://x",
            "--token",
            "t",
            "--root",
            "/a",
            "--root",
            "/b",
            "--read-only",
        ]);
        let Command::Connect(a) = c.command else {
            panic!("connect")
        };
        assert_eq!(a.roots.len(), 2);
        assert!(a.read_only && !a.no_exec);
    }
}
