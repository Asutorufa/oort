//! `save_attachment`: copies a file attached in the chat into the workspace (#270), where the
//! other workspace tools can work on it. Nothing is unpacked or run.
//!
//! It is part of the `workspace` tool group and writes like `write_file`: the same path checks
//! and read-only roots (local and SSH), Plan Mode and approvals.

use std::sync::Arc;

use async_trait::async_trait;
use oort_agent::{Lineage, LocalTool, Tool, ToolContext, ToolError, ToolOutput};
use oort_llm::ToolDefinition;
use oort_storage::attachments::AttachmentStore;
use oort_tools::WorkspaceSet;
use oort_tools::builtin::workspace::check_writable;
use serde_json::{Value, json};

use crate::registry::Registry;

pub const SAVE_ATTACHMENT: &str = "save_attachment";

const DESCRIPTION: &str = "Copy an image or file attached in this chat (identified by its \
`attachment_id`) into the workspace, byte for byte, so that run_command, read_file and other \
tools can work on it. Use it for archives, traces and other files whose content you were not \
shown, and for the rest of a truncated text file. Nothing is unpacked: do that with run_command. \
An existing file is kept unless `overwrite` is true. Refused on read-only roots.";

/// Whose attachments may be copied.
#[derive(Clone)]
pub struct AttachmentSource {
    pub store: Arc<dyn AttachmentStore>,
    pub session_id: String,
}

pub struct SaveAttachment {
    pub workspace: Arc<WorkspaceSet>,
    /// Absent while only freezing a catalog.
    pub source: Option<AttachmentSource>,
}

impl Tool for SaveAttachment {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            SAVE_ATTACHMENT,
            DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "attachment_id": { "type": "string", "description": "attachment_id of an image or file attached in this chat" },
                    "path": { "type": "string", "description": "destination file, relative to the workspace root (or `<root>/<path>` in multi-root projects), e.g. 'uploads/trace.tar.gz'" },
                    "root": { "type": "string", "description": "optional root alias in a multi-root project" },
                    "overwrite": { "type": "boolean", "description": "replace an existing file (default false)" }
                },
                "required": ["attachment_id", "path"]
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        false
    }
}

impl Registry {
    /// Whether the external agent of a session reaches the tool: it gets Oort's internal MCP
    /// server, and the session has a workspace of its own to write to.
    pub(crate) async fn agent_saves_attachments(
        &self,
        session_id: &str,
        lineage: &Lineage,
    ) -> bool {
        let Ok(binding) = self.acp_agents.acp_binding(session_id).await else {
            return false;
        };
        let Some(agent_id) = binding.acp_agent_id else {
            return false;
        };
        self.acp_agents
            .get_acp_agent(&agent_id)
            .await
            .is_ok_and(|rec| rec.options.expose_oort_internal_mcp)
            && !lineage.lacks_workspace()
            && self.workspace_set_for_lineage(lineage).await.is_some()
    }
}

fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

#[async_trait]
impl LocalTool for SaveAttachment {
    async fn run(&self, args: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let required = |key: &str| {
            text(&args, key).ok_or_else(|| {
                ToolError::InvalidArguments(format!("missing string argument `{key}`"))
            })
        };
        let id = required("attachment_id")?;
        let path = required("path")?;
        let overwrite = args
            .get("overwrite")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let source = self
            .source
            .as_ref()
            .ok_or_else(|| ToolError::Failed("no session to read attachments from".into()))?;
        let failed = |e: oort_agent::StoreError| ToolError::Failed(e.to_string());

        let attachment = source
            .store
            .get_attachment(id)
            .await
            .map_err(failed)?
            .ok_or_else(|| ToolError::Failed(format!("unknown attachment `{id}`")))?;
        if attachment.session_id.as_deref() != Some(source.session_id.as_str()) {
            return Err(ToolError::Failed(format!(
                "attachment `{id}` does not belong to this session"
            )));
        }

        let (target, rel) = self.workspace.resolve_target(text(&args, "root"), path)?;
        check_writable(target)?;
        let mut file = source
            .store
            .open_attachment(&attachment)
            .await
            .map_err(failed)?;
        let saved = tokio::select! {
            saved = target.backend.write_stream(rel, attachment.size_bytes, &mut file, overwrite) => saved?,
            _ = ctx.cancel.cancelled() => return Err(ToolError::Failed("cancelled".into())),
        };
        let shown = if self.workspace.is_multi_root() && !target.alias.is_empty() {
            format!("{}/{saved}", target.alias)
        } else {
            saved
        };
        Ok(ToolOutput::ok(
            json!({
                "path": shown,
                "bytes": attachment.size_bytes,
                "mime_type": attachment.mime_type,
                "attachment_id": attachment.id,
            })
            .to_string(),
        ))
    }
}
