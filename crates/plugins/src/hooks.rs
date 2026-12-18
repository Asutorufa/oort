//! Calling hooks and reading their answers.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use crate::bundle::Plugin;
use crate::manifest::{HookDecl, HookMode};
use crate::process::{Persistent, RunError, run_once};

/// The names hook globs and renderers may use for a tool: `srv__tool` is also `srv:tool` and
/// `mcp:srv:tool`.
pub fn tool_aliases(tool: &str) -> Vec<String> {
    let mut out = vec![tool.to_string()];
    if let Some((server, name)) = tool.split_once("__") {
        out.push(format!("{server}:{name}"));
        out.push(format!("mcp:{server}:{name}"));
    }
    out
}

/// What a hook asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum HookAction {
    Allow,
    Block {
        reason: String,
    },
    /// New arguments for the call.
    Modify {
        args: Value,
    },
    /// Text for the model: after the tool result, or at the start of the session.
    Append {
        text: String,
    },
}

impl HookAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            HookAction::Allow => "allow",
            HookAction::Block { .. } => "block",
            HookAction::Modify { .. } => "modify",
            HookAction::Append { .. } => "append",
        }
    }

    /// No answer means `allow`; an unknown one is an error, not a silent pass.
    pub fn parse(v: &Value) -> Result<Self, RunError> {
        if v.is_null() {
            return Ok(HookAction::Allow);
        }
        let text = |keys: &[&str]| {
            keys.iter()
                .find_map(|k| v.get(k).and_then(Value::as_str))
                .map(str::to_string)
        };
        match v.get("action").and_then(Value::as_str) {
            Some("allow") | None if v.is_object() => Ok(HookAction::Allow),
            Some("block") => Ok(HookAction::Block {
                reason: text(&["reason"]).unwrap_or_else(|| "blocked".into()),
            }),
            Some("modify") => match v.get("args") {
                Some(args) if args.is_object() => Ok(HookAction::Modify { args: args.clone() }),
                _ => Err(RunError::BadAnswer(
                    "`modify` needs an `args` object".into(),
                )),
            },
            Some("append") => match text(&["text", "output"]) {
                Some(text) => Ok(HookAction::Append { text }),
                None => Err(RunError::BadAnswer("`append` needs a `text`".into())),
            },
            other => Err(RunError::BadAnswer(format!("unknown action {other:?}"))),
        }
    }
}

/// Runs hooks, keeping one process per plugin and `persistent` command.
#[derive(Default)]
pub struct HookRunner {
    persistent: Mutex<BTreeMap<(String, String), Arc<Persistent>>>,
}

impl HookRunner {
    pub async fn call(
        &self,
        plugin: &Plugin,
        hook: &HookDecl,
        input: Value,
    ) -> Result<HookAction, RunError> {
        let timeout = Duration::from_millis(hook.timeout_ms);
        let answer = self
            .call_json(plugin, hook.mode, &hook.command, input, timeout)
            .await?;
        HookAction::parse(&answer)
    }

    /// Sends `input` to a plugin command and returns its raw answer.
    pub(crate) async fn call_json(
        &self,
        plugin: &Plugin,
        mode: HookMode,
        command: &str,
        input: Value,
        timeout: Duration,
    ) -> Result<Value, RunError> {
        match mode {
            HookMode::Oneshot => run_once(plugin.id(), &plugin.dir, command, &input, timeout).await,
            HookMode::Persistent => {
                let process = self
                    .persistent
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .entry((plugin.id().to_string(), command.to_string()))
                    .or_insert_with(|| Arc::new(Persistent::new(plugin.id(), &plugin.dir, command)))
                    .clone();
                process.call(input, timeout).await
            }
        }
    }

    /// Stops every persistent process: the next call starts the files as they are now.
    pub fn reset(&self) {
        self.persistent
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}
