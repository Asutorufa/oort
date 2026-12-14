//! The skills extension (`io.modelcontextprotocol/skills`, SEP-2640): `skills/list`,
//! `skills/get` and digest-verified reads of a skill's `skill://` files.
//!
//! Content is verified on every read (size and SHA-256 against the entry). A digest match is
//! no trust boundary — the entry comes from the same server — so the host binds approvals to
//! [`McpSkill::fingerprint`] and asks again when it changes.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{McpClient, McpError, decode};
use crate::protocol::{ListSkillsResult, McpSkill, SKILLS_EXTENSION, SkillResource, verify_digest};

/// A skill whose `SKILL.md` was read and verified.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedSkill {
    pub entry: McpSkill,
    /// The whole `SKILL.md` (frontmatter included).
    pub text: String,
    pub fingerprint: String,
}

impl McpClient {
    /// Whether the server declares the skills extension (and resources, which it needs).
    pub fn supports_skills(&self) -> bool {
        self.server.extension(SKILLS_EXTENSION).is_some() && self.server.supports_resources()
    }

    fn with_meta(&self, mut params: Value) -> Value {
        params["_meta"] = self.request_meta();
        params
    }

    /// Every skill the server lists, following `nextCursor`. Invalid entries are skipped
    /// (logged). Empty when the server does not declare the extension.
    pub async fn list_skills(&self) -> Result<Vec<McpSkill>, McpError> {
        if !self.supports_skills() {
            return Ok(Vec::new());
        }
        let mut skills = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut params = json!({});
            if let Some(c) = &cursor {
                params["cursor"] = json!(c);
            }
            let page: ListSkillsResult = decode(
                self.call(
                    "skills/list",
                    Some(self.with_meta(params)),
                    &CancellationToken::new(),
                )
                .await?,
            )?;
            for raw in page.skills {
                match serde_json::from_value::<McpSkill>(raw) {
                    Ok(s) => match s.validate() {
                        Ok(()) => skills.push(s),
                        Err(e) => {
                            tracing::warn!(server = %self.name, error = %e, "skipping MCP skill")
                        }
                    },
                    Err(e) => {
                        tracing::warn!(server = %self.name, error = %e, "skipping malformed MCP skill")
                    }
                }
            }
            match page.next_cursor {
                Some(next) if Some(&next) != cursor.as_ref() => cursor = Some(next),
                _ => return Ok(skills),
            }
        }
    }

    /// `skills/get` for one `SKILL.md` URI.
    pub async fn get_skill(&self, uri: &str) -> Result<McpSkill, McpError> {
        let v = self
            .call(
                "skills/get",
                Some(self.with_meta(json!({ "uri": uri }))),
                &CancellationToken::new(),
            )
            .await?;
        let skill: McpSkill = decode(v.get("skill").cloned().unwrap_or(Value::Null))?;
        skill.validate().map_err(McpError::Decode)?;
        Ok(skill)
    }

    /// Reads one listed file of a skill and checks it against the entry.
    pub async fn read_skill_file(
        &self,
        file: &SkillResource,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, McpError> {
        let read = self.read_resource(&file.uri, cancel).await?;
        let contents = read
            .contents
            .into_iter()
            .find(|c| c.uri == file.uri)
            .ok_or_else(|| McpError::Decode(format!("`{}` was not returned", file.uri)))?;
        let bytes = match (contents.text, contents.blob) {
            (Some(t), _) => t.into_bytes(),
            (None, Some(b)) => STANDARD
                .decode(b)
                .map_err(|e| McpError::Decode(format!("`{}`: {e}", file.uri)))?,
            (None, None) => Vec::new(),
        };
        verify_digest(file, &bytes).map_err(McpError::Decode)?;
        Ok(bytes)
    }

    /// Reads and verifies a skill's `SKILL.md`. A `"dynamic"` skill cannot be bound to its
    /// content and is refused.
    pub async fn load_skill(&self, entry: &McpSkill) -> Result<LoadedSkill, McpError> {
        let fingerprint = entry.fingerprint().ok_or_else(|| {
            McpError::Decode(format!(
                "skill `{}` has dynamic resources and cannot be verified",
                entry.name()
            ))
        })?;
        let file = entry
            .skill_md()
            .ok_or_else(|| McpError::Decode(format!("skill `{}` has no SKILL.md", entry.name())))?;
        let bytes = self
            .read_skill_file(file, &CancellationToken::new())
            .await?;
        let text = String::from_utf8(bytes)
            .map_err(|_| McpError::Decode(format!("`{}` is not UTF-8", file.uri)))?;
        Ok(LoadedSkill {
            entry: entry.clone(),
            text,
            fingerprint,
        })
    }
}
