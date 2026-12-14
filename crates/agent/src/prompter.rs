//! Asking the user something while a tool is running (an MCP server's `elicitation/create`).
//!
//! Unlike `ask_user`, which is a tool call of its own, these questions come from inside a call
//! that is already executing: the host shows them next to the running call and the answer goes
//! back to the tool, never into the history.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// What is asked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ElicitationKind {
    /// Fill in a form described by a flat JSON Schema object.
    Form { schema: Value },
    /// Open a link (and finish something there).
    Url {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        elicitation_id: Option<String>,
    },
}

/// One question from a running tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ElicitationRequest {
    /// Who asks (the MCP server's name).
    pub source: String,
    pub message: String,
    #[serde(flatten)]
    pub kind: ElicitationKind,
}

/// The user's answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ElicitationResponse {
    Accept {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<BTreeMap<String, Value>>,
    },
    Decline,
    Cancel,
}

/// Shows questions of running tools to the user. Provided by the host per session.
#[async_trait]
pub trait UserPrompter: Send + Sync {
    /// Asks on behalf of tool call `call_id` and waits for the answer. `cancel` is the call's
    /// token: when it fires the question is withdrawn and [`ElicitationResponse::Cancel`]
    /// returned.
    async fn elicit(
        &self,
        call_id: &str,
        request: ElicitationRequest,
        cancel: &CancellationToken,
    ) -> ElicitationResponse;
}

pub type SharedPrompter = Arc<dyn UserPrompter>;
