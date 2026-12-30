//! Lends managed command PTYs to the tools.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use oort_agent::ToolError;
use oort_tools::{CommandExitStatus, CommandPtySpec, CommandTerminalBackend, ManagedCommandHandle};
use tokio::sync::broadcast;

use crate::{Terminal, TerminalManager};

pub(crate) struct ManagedTerminalHandleImpl {
    term: Arc<Terminal>,
    mgr: Arc<TerminalManager>,
}

#[async_trait]
impl ManagedCommandHandle for ManagedTerminalHandleImpl {
    fn term_id(&self) -> &str {
        &self.term.id
    }

    fn subscribe_chunks(&self) -> broadcast::Receiver<Vec<u8>> {
        let mut src = self.term.out.subscribe();
        let (tx, rx) = broadcast::channel(256);
        let done = self.term.done.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    chunk = src.recv() => match chunk {
                        Ok(bytes) => {
                            if tx.send(bytes.to_vec()).is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                    _ = done.cancelled() => {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                        while let Ok(bytes) = src.try_recv() {
                            let _ = tx.send(bytes.to_vec());
                        }
                        break;
                    }
                }
            }
        });
        rx
    }

    fn output(&self, byte_limit: Option<usize>) -> (String, bool, Option<CommandExitStatus>) {
        self.term.command_output(byte_limit)
    }

    async fn wait_for_exit(&self) -> CommandExitStatus {
        self.term.done.cancelled().await;
        let st = self.term.st();
        CommandExitStatus {
            exit_code: st.exit_code,
            signal: st.signal.clone(),
            aborted_by_user: st.aborted_by_user,
        }
    }

    fn kill(&self) {
        self.term.stop_gracefully(false);
    }

    fn release(&self) {
        let _ = self.mgr.release(&self.term.id, false);
    }
}

/// Wrapper implementing [`CommandTerminalBackend`] over an `Arc<TerminalManager>`.
pub struct TerminalBackendAdapter(pub Arc<TerminalManager>);

#[async_trait]
impl CommandTerminalBackend for TerminalBackendAdapter {
    async fn spawn_command(
        &self,
        spec: CommandPtySpec,
    ) -> Result<Arc<dyn ManagedCommandHandle>, ToolError> {
        let term = self
            .0
            .spawn_any_command(spec)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        Ok(Arc::new(ManagedTerminalHandleImpl {
            term,
            mgr: Arc::clone(&self.0),
        }))
    }
}
