//! The note that stands in for a file whose content is not sent (#270).

use oort_storage::attachments::Attachment;

pub const USE_SAVE_ATTACHMENT: &str = "Use save_attachment to copy it into the workspace.";
/// For external agents, which reach the tool through Oort's internal MCP server.
pub const USE_OORT_MCP: &str = "Use the save_attachment tool of the `oort` MCP server to copy it \
into the workspace.";
pub const NOT_AVAILABLE: &str = "Its content cannot be opened in this session: there is no \
workspace, or no tool to copy it there. Tell the user so instead of guessing what it holds.";

/// Built only from what never changes about a stored file, so that earlier turns keep their
/// bytes in later requests. `what_to_do` says how the reader gets at the file.
pub fn opaque(attachment: &Attachment, filename: Option<&str>, what_to_do: &str) -> String {
    let mut out = format!("[Attached file: attachment_id={}", attachment.id);
    if let Some(name) = filename.filter(|n| !n.is_empty()) {
        out.push_str(&format!(", filename={name:?}"));
    }
    out.push_str(&format!(
        ", media_type={}, size={} bytes. {what_to_do}]",
        attachment.mime_type, attachment.size_bytes
    ));
    out
}
