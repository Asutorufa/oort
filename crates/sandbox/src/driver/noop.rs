//! Pass-through driver: the command runs with the host user's full privileges.

use async_trait::async_trait;

use crate::{
    Capabilities, CommandSpec, SandboxAvailability, SandboxDriver, SandboxError, SandboxPolicy,
    WrappedCommand,
};

/// Explicitly unsandboxed.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopDriver;

#[async_trait]
impl SandboxDriver for NoopDriver {
    fn id(&self) -> &'static str {
        "none"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    async fn probe(&self) -> SandboxAvailability {
        SandboxAvailability::Available {
            path: None,
            detail: Some("unsandboxed (host privileges)".into()),
        }
    }

    fn wrap(&self, cmd: &CommandSpec, _: &SandboxPolicy) -> Result<WrappedCommand, SandboxError> {
        Ok(WrappedCommand::plain(cmd.clone()))
    }
}
