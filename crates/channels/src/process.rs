//! The adapter of plugin channels: the NDJSON requests of [`DuplexProcess`].

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use oort_plugins::{DuplexProcess, RunError};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::adapter::{
    ATTEMPT_TIMEOUT, Capabilities, ChannelAdapter, ChannelError, ChannelTarget,
    DEFAULT_MESSAGE_LEN, InboundTransport, OutboundMessage, ReactionStatus, SentMessageRef,
};
use crate::chunk;
use crate::event::InboundEvent;

/// Each request to a channel process (a delivery attempt allows 10 s).
const CALL_TIMEOUT: Duration = Duration::from_secs(8);
/// Platforms give up on a webhook after about ten seconds themselves.
pub const WEBHOOK_TIMEOUT: Duration = Duration::from_secs(10);

/// `env:NAME` values of the configuration, replaced by the variable's value.
pub fn resolve_env(config: &Value) -> Result<Value, String> {
    fn walk(v: &Value, at: &str) -> Result<Value, String> {
        Ok(match v {
            Value::String(s) => match s.strip_prefix("env:") {
                Some(name)
                    if !name.is_empty()
                        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') =>
                {
                    Value::String(
                        std::env::var(name)
                            .map_err(|_| format!("{at}: env:{name} is not set on the server"))?,
                    )
                }
                _ => v.clone(),
            },
            Value::Object(m) => Value::Object(
                m.iter()
                    .map(|(k, x)| Ok((k.clone(), walk(x, k)?)))
                    .collect::<Result<_, String>>()?,
            ),
            Value::Array(a) => Value::Array(
                a.iter()
                    .map(|x| walk(x, at))
                    .collect::<Result<_, String>>()?,
            ),
            other => other.clone(),
        })
    }
    walk(config, "config")
}

/// [`ChannelAdapter`] over a channel process.
pub struct PluginChannelAdapter {
    pub process: Arc<DuplexProcess>,
    pub can: Capabilities,
    pub media_timeout: Duration,
    /// Where files are handed over, for kinds that take them.
    pub staging: Option<PathBuf>,
}

fn failed(e: RunError) -> ChannelError {
    match e {
        RunError::Timeout(_) => ChannelError::Timeout,
        RunError::Retry {
            message,
            retryable,
            retry_after_ms,
        } => ChannelError::Rejected {
            message,
            retryable,
            retry_after: retry_after_ms.map(Duration::from_millis),
        },
        other => ChannelError::Delivery(other.to_string()),
    }
}

/// The message reference in an answer.
fn sent(answer: &Value) -> Result<SentMessageRef, ChannelError> {
    serde_json::from_value(answer.get("ref").cloned().unwrap_or(Value::Null)).map_err(|e| {
        ChannelError::Delivery(format!(
            "the plugin's `ref` is not a message reference: {e}"
        ))
    })
}

impl PluginChannelAdapter {
    async fn call(&self, method: &str, params: Value) -> Result<Value, ChannelError> {
        self.call_for(method, params, CALL_TIMEOUT).await
    }

    async fn call_for(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, ChannelError> {
        self.process
            .call(method, params, timeout)
            .await
            .map_err(failed)
    }

    /// Nothing is asked of a channel that did not declare it.
    fn needs(&self, declared: bool, what: &'static str) -> Result<(), ChannelError> {
        match declared {
            true => Ok(()),
            false => Err(ChannelError::Unsupported(what)),
        }
    }
}

#[async_trait]
impl ChannelAdapter for PluginChannelAdapter {
    fn capabilities(&self) -> Capabilities {
        self.can
    }

    fn formats(&self) -> Vec<String> {
        let answer = self.process.init_answer();
        let list = answer.get("formats").and_then(Value::as_array);
        list.into_iter()
            .flatten()
            .filter_map(|f| f.as_str().map(str::to_string))
            .collect()
    }

    fn max_message_len(&self) -> usize {
        self.process
            .init_answer()
            .get("max_message_len")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n > 0)
            .map_or(DEFAULT_MESSAGE_LEN, |n| {
                n.clamp(chunk::MIN_LEN, chunk::MAX_LEN)
            })
    }

    fn staging_dir(&self) -> Option<PathBuf> {
        self.staging.clone()
    }

    fn timeout(&self, msg: &OutboundMessage) -> Duration {
        match msg.attachments.is_empty() {
            true => ATTEMPT_TIMEOUT,
            // The call itself gives up first, and says so.
            false => self.media_timeout + Duration::from_secs(2),
        }
    }

    async fn stream_start(&self, msg: &OutboundMessage) -> Result<SentMessageRef, ChannelError> {
        self.needs(self.can.stream, "stream")?;
        sent(&self.call("stream_start", json!({ "message": msg })).await?)
    }

    async fn stream_delta(
        &self,
        stream: &SentMessageRef,
        delta: &str,
        msg: &OutboundMessage,
    ) -> Result<(), ChannelError> {
        self.needs(self.can.stream, "stream")?;
        let params = json!({ "target": stream, "delta": delta, "message": msg });
        self.call("stream_delta", params).await.map(drop)
    }

    async fn stream_end(
        &self,
        stream: &SentMessageRef,
        msg: &OutboundMessage,
    ) -> Result<(), ChannelError> {
        self.needs(self.can.stream, "stream")?;
        let params = json!({ "target": stream, "message": msg });
        self.call("stream_end", params).await.map(drop)
    }

    async fn send(&self, msg: &OutboundMessage) -> Result<SentMessageRef, ChannelError> {
        let timeout = match msg.attachments.is_empty() {
            true => CALL_TIMEOUT,
            false => self.media_timeout,
        };
        sent(
            &self
                .call_for("send", json!({ "message": msg }), timeout)
                .await?,
        )
    }

    async fn edit(
        &self,
        target: &SentMessageRef,
        msg: &OutboundMessage,
    ) -> Result<(), ChannelError> {
        self.needs(self.can.edit, "edit messages")?;
        let params = json!({ "target": target, "message": msg });
        self.call("edit", params).await.map(drop)
    }

    async fn delete(&self, target: &SentMessageRef) -> Result<(), ChannelError> {
        self.needs(self.can.delete, "delete messages")?;
        self.call("delete", json!({ "target": target }))
            .await
            .map(drop)
    }

    async fn typing(&self, target: &ChannelTarget, action: &str) -> Result<(), ChannelError> {
        self.needs(self.can.typing, "show typing")?;
        self.call("typing", json!({ "target": target, "action": action }))
            .await
            .map(drop)
    }

    async fn react(
        &self,
        target: &SentMessageRef,
        emoji: &str,
        remove: bool,
        status: Option<ReactionStatus>,
    ) -> Result<(), ChannelError> {
        self.needs(self.can.reactions, "react")?;
        let mut params = json!({ "target": target, "emoji": emoji, "remove": remove });
        if let Some(status) = status {
            params["status"] = json!(status);
        }
        self.call("react", params).await.map(drop)
    }

    async fn webhook(&self, request: &Value) -> Result<Value, ChannelError> {
        self.needs(self.can.webhook, "take webhooks")?;
        // Nested: `method` at the top is the protocol's own.
        self.call_for("webhook", json!({ "request": request }), WEBHOOK_TIMEOUT)
            .await
    }

    async fn health_check(&self) -> Result<(), ChannelError> {
        self.call("health_check", Value::Null).await.map(drop)
    }
}

/// Inbound events come from the process itself, through the supervisor.
#[async_trait]
impl InboundTransport for PluginChannelAdapter {
    async fn start(&self, _tx: mpsc::Sender<InboundEvent>) -> Result<(), ChannelError> {
        Ok(())
    }

    async fn shutdown(&self) {
        self.process.shutdown().await;
    }
}
