//! One structured answer from a `codex app-server` agent outside any session (#218).
//!
//! Works like the thread titles ([`super::title`]): its own app-server process, an ephemeral
//! thread (never stored or listed), one read-only turn with `approval_policy: never` whose answer
//! follows `outputSchema`, on the account's small model when it has one. When Codex rejects that
//! or ends without an answer, it is tried once more with the agent's default model and Codex's
//! defaults. Used to route trigger events with the agent's own sign-in.

use std::time::Duration;

use oort_codex_app_server::protocol::{
    CodexNotification, ModelListParams, ThreadItem, ThreadStartParams, TurnStartParams, UserInput,
};
use oort_codex_app_server::{CodexClient, CodexEvent};
use oort_storage::acp::AcpAgentRecord;
use serde_json::Value;
use tokio::sync::mpsc;

use super::config::sandbox_policy_json;
use super::runtime::process_spec;
use crate::registry::Registry;

/// The agent's answer: the text of its message, which follows `schema` unless Codex ignored it.
pub(crate) async fn ask_json(
    registry: &Registry,
    rec: &AcpAgentRecord,
    prompt: &str,
    schema: Value,
    timeout: Duration,
) -> Result<String, String> {
    let cwd = crate::acp::config::working_dir(rec, None).unwrap_or_else(|| {
        std::env::current_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "/".into())
    });
    let spec = process_spec(registry, rec, Some(&cwd), vec![])
        .await
        .map_err(|e| e.to_string())?;
    let startup = Duration::from_secs(rec.options.startup_timeout_secs);
    let connected = oort_codex_app_server::connect(&spec, startup)
        .await
        .map_err(|e| format!("Codex agent `{}`: {e}", rec.name))?;
    let (client, mut events) = (connected.client, connected.events);
    let work = async {
        let models = client
            .list_models(ModelListParams::default())
            .await
            .map(|r| r.data)
            .unwrap_or_default();
        let current = rec.options.default_model.clone().or_else(|| {
            models
                .iter()
                .find(|m| m.is_default)
                .map(|m| m.effective_id().to_string())
        });
        let small = super::title::title_model(&models, current.as_deref());
        let strict = Turn {
            model: small,
            schema: Some(schema),
        };
        match attempt(&client, &mut events, &cwd, prompt, strict).await {
            Ok(text) => Ok(text),
            Err(first) => {
                let lenient = Turn {
                    model: current,
                    schema: None,
                };
                attempt(&client, &mut events, &cwd, prompt, lenient)
                    .await
                    .map_err(|second| format!("{first}; then {second}"))
            }
        }
    };
    let answer = tokio::time::timeout(timeout, work)
        .await
        .unwrap_or_else(|_| Err("the Codex turn timed out".into()));
    client.shutdown().await;
    answer
}

struct Turn {
    model: Option<String>,
    /// With a schema the turn also asks for low effort.
    schema: Option<Value>,
}

async fn attempt(
    client: &CodexClient,
    events: &mut mpsc::Receiver<CodexEvent>,
    cwd: &str,
    prompt: &str,
    turn: Turn,
) -> Result<String, String> {
    let thread = client
        .thread_start(ThreadStartParams {
            model: turn.model.clone(),
            cwd: Some(cwd.to_string()),
            approval_policy: Some("never".into()),
            sandbox: Some("read-only".into()),
            service_name: Some("oort".into()),
            ephemeral: Some(true),
            developer_instructions: None,
        })
        .await
        .map_err(|e| format!("thread not started: {e}"))?
        .thread
        .id;
    let strict = turn.schema.is_some();
    client
        .turn_start(TurnStartParams {
            thread_id: thread.clone(),
            input: vec![UserInput::Text {
                text: prompt.to_string(),
            }],
            cwd: Some(cwd.to_string()),
            approval_policy: Some("never".into()),
            sandbox_policy: Some(sandbox_policy_json("read-only", cwd)),
            model: turn.model,
            effort: strict.then(|| "low".into()),
            summary: None,
            collaboration_mode: None,
            output_schema: turn.schema,
        })
        .await
        .map_err(|e| format!("turn not started: {e}"))?;
    let answer = answer_of(events, &thread).await;
    let _ = client.thread_unsubscribe(&thread).await;
    answer
}

/// Waits for the thread's agent message; nothing it asks for is granted.
async fn answer_of(
    events: &mut mpsc::Receiver<CodexEvent>,
    thread: &str,
) -> Result<String, String> {
    let ours = |t: &Option<String>| t.as_deref().is_none_or(|t| t == thread);
    while let Some(event) = events.recv().await {
        match event {
            CodexEvent::ServerRequest(r) => r.respond_error(-32000, "not allowed here"),
            CodexEvent::Notification(CodexNotification::ItemCompleted {
                thread_id,
                item: ThreadItem::AgentMessage { text, .. },
                ..
            }) if ours(&thread_id) && !text.trim().is_empty() => return Ok(text),
            CodexEvent::Notification(CodexNotification::TurnCompleted { thread_id, .. })
                if ours(&thread_id) =>
            {
                return Err("the turn ended without an answer".into());
            }
            CodexEvent::Notification(_) => {}
        }
    }
    Err("the Codex process ended".into())
}
