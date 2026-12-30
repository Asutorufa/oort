use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use super::{NodeHandle, StreamHandle};
use crate::{Capability, ProcessSpec, Program, RemoteError, StreamControl, StreamOpen};

/// A program on a node whose stdio is forwarded here (an external agent).
#[derive(Debug, Clone)]
pub struct StdioSpec {
    pub node: Arc<NodeHandle>,
    /// Absolute, inside a declared root.
    pub cwd: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

impl PartialEq for StdioSpec {
    fn eq(&self, o: &Self) -> bool {
        self.node.id == o.node.id
            && self.cwd == o.cwd
            && self.command == o.command
            && self.args == o.args
            && self.env == o.env
    }
}

impl Eq for StdioSpec {}

impl StdioSpec {
    pub async fn spawn(&self) -> Result<StreamHandle, RemoteError> {
        self.node.require(Capability::StdioProxy)?;
        let spec = ProcessSpec {
            root: self.cwd.clone(),
            cwd: String::new(),
            program: Program::Exec {
                command: self.command.clone(),
                args: self.args.clone(),
            },
            env: self.env.clone(),
            stdin: true,
            pty: None,
        };
        self.node.open(StreamOpen::Process(spec)).await
    }
}

impl StreamHandle {
    /// Asks the process to stop and kills it after `grace`.
    pub async fn stop(mut self, grace: Duration) {
        self.controls().send(StreamControl::Terminate);
        let _ = tokio::time::timeout(grace, self.wait()).await;
    }
}
