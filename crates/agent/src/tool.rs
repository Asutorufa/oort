//! Tool definitions (schema + metadata) and the execution backend, kept separate.
//!
//! - [`Tool`]: what the model sees (name, description, JSON Schema) plus scheduling metadata.
//! - [`ToolExecutor`]: where calls run (local process, sandbox, MCP server, …).

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use oort_llm::{ImageSource, ToolCall, ToolDefinition};
use serde_json::Value;
use thiserror::Error;
use tokio_util::sync::CancellationToken;

use crate::error::AgentError;

/// Key used to wrap tool arguments that the model emitted as invalid JSON.
/// The call is kept in history as `{ INVALID_ARGUMENTS_KEY: "<raw>" }` (a valid object for
/// every provider) and answered with an error result instead of being executed.
pub const INVALID_ARGUMENTS_KEY: &str = "__invalid_json_arguments__";

/// Static description of a tool.
pub trait Tool: Send + Sync {
    /// Schema sent to the model. Must be deterministic (no `HashMap`-backed values).
    fn definition(&self) -> ToolDefinition;

    /// Read-only tools may run concurrently with each other; others run sequentially.
    fn is_read_only(&self) -> bool {
        false
    }
}

/// Sink for streaming incremental tool output (`stdout` / `stderr`) while a tool runs.
type OutputCallback = dyn Fn(&str, &str) + Send + Sync;

#[derive(Clone)]
pub struct ToolOutputSink(Arc<OutputCallback>);

impl ToolOutputSink {
    pub fn new(f: impl Fn(&str, &str) + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    pub fn emit(&self, stream: &str, delta: &str) {
        if !delta.is_empty() {
            (self.0)(stream, delta);
        }
    }
}

/// Batches live tool output so a noisy build does not flood event subscribers (#107).
///
/// Chunks of one stream are joined and sent once [`Self::MAX_BYTES`] are pending, when the
/// stream switches (`stdout` ↔ `stderr`, so ordering is kept), or [`Self::FLUSH_AFTER`]
/// after the first pending byte. Call [`Self::flush`] when the tool finishes.
pub struct CoalescedOutput {
    send: Box<OutputCallback>,
    pending: std::sync::Mutex<Pending>,
}

#[derive(Default)]
struct Pending {
    stream: String,
    text: String,
    /// A delayed flush is scheduled.
    armed: bool,
}

impl CoalescedOutput {
    pub const MAX_BYTES: usize = 4096;
    pub const FLUSH_AFTER: std::time::Duration = std::time::Duration::from_millis(120);

    pub fn new(send: impl Fn(&str, &str) + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            send: Box::new(send),
            pending: std::sync::Mutex::default(),
        })
    }

    /// A sink that feeds this coalescer.
    pub fn sink(self: &Arc<Self>) -> ToolOutputSink {
        let me = Arc::clone(self);
        ToolOutputSink::new(move |stream, delta| me.push(stream, delta))
    }

    pub fn push(self: &Arc<Self>, stream: &str, delta: &str) {
        if delta.is_empty() {
            return;
        }
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if !p.text.is_empty() && p.stream != stream {
            (self.send)(&p.stream, &p.text);
            p.text.clear();
        }
        if p.stream != stream {
            p.stream = stream.to_string();
        }
        p.text.push_str(delta);
        if p.text.len() >= Self::MAX_BYTES {
            (self.send)(&p.stream, &p.text);
            p.text.clear();
            return;
        }
        if !p.armed {
            match tokio::runtime::Handle::try_current() {
                Ok(rt) => {
                    p.armed = true;
                    let me = Arc::clone(self);
                    rt.spawn(async move {
                        tokio::time::sleep(Self::FLUSH_AFTER).await;
                        me.flush();
                    });
                }
                // No runtime to schedule a timer on: send at once.
                Err(_) => {
                    (self.send)(&p.stream, &p.text);
                    p.text.clear();
                }
            }
        }
    }

    /// Sends whatever is pending.
    pub fn flush(&self) {
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        p.armed = false;
        if !p.text.is_empty() {
            (self.send)(&p.stream, &p.text);
            p.text.clear();
        }
    }
}

impl std::fmt::Debug for ToolOutputSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ToolOutputSink(..)")
    }
}

/// Per-call execution context.
#[derive(Clone)]
pub struct ToolContext {
    pub call_id: String,
    /// Cancelled on `Interrupt` or session cancel. Long-running tools should observe it.
    pub cancel: CancellationToken,
    /// Optional live output sink for long-running tools.
    pub output: Option<ToolOutputSink>,
    /// Asks the user something on behalf of the running call (MCP elicitation), if the host
    /// can show such questions.
    pub prompter: Option<crate::prompter::SharedPrompter>,
}

impl std::fmt::Debug for ToolContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolContext")
            .field("call_id", &self.call_id)
            .field("cancel", &self.cancel)
            .field("output", &self.output)
            .field("prompter", &self.prompter.is_some())
            .finish()
    }
}

impl ToolContext {
    pub fn new(call_id: impl Into<String>, cancel: CancellationToken) -> Self {
        Self {
            call_id: call_id.into(),
            cancel,
            output: None,
            prompter: None,
        }
    }

    pub fn with_prompter(mut self, prompter: Option<crate::prompter::SharedPrompter>) -> Self {
        self.prompter = prompter;
        self
    }

    pub fn with_output(mut self, sink: ToolOutputSink) -> Self {
        self.output = Some(sink);
        self
    }

    /// Emits a live output chunk (`"stdout"` or `"stderr"`) if a sink is attached.
    pub fn emit_output(&self, stream: &str, delta: &str) {
        if let Some(sink) = &self.output {
            sink.emit(stream, delta);
        }
    }
}

/// Successful tool output (which may still be a model-visible error, e.g. non-zero exit).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutput {
    pub content: String,
    pub is_error: bool,
    /// Binary results (images, audio, documents). They never enter the history: a host that
    /// stores them replaces them with references in `content`, otherwise they are dropped.
    pub files: Vec<ToolFile>,
    /// Pictures for the model to look at (`view_image`, an image `web_fetch` or `read_file`).
    /// They become [`oort_llm::ToolResult::images`]; a host with an attachment store swaps
    /// [`ImageSource::Base64`] for [`ImageSource::Attachment`] so the history stays small.
    pub images: Vec<ImageSource>,
}

/// One binary result of a tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolFile {
    /// As declared by the tool; not to be trusted.
    pub mime_type: String,
    /// Suggested name, if the tool gave one.
    pub filename: Option<String>,
    pub bytes: Vec<u8>,
}

impl ToolOutput {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
            files: Vec::new(),
            images: Vec::new(),
        }
    }

    pub fn error(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: true,
            files: Vec::new(),
            images: Vec::new(),
        }
    }
}

/// Tool-level failure. Always converted into `ToolResult { is_error: true }`, never fatal.
#[derive(Debug, Error)]
pub enum ToolError {
    #[error("unknown tool: {0}")]
    NotFound(String),
    #[error("invalid arguments: {0}")]
    InvalidArguments(String),
    #[error("{0}")]
    Failed(String),
    #[error("cancelled")]
    Cancelled,
}

/// What a proxy tool call (one that runs another tool named in its arguments) stands for.
#[derive(Debug, Clone, PartialEq)]
pub enum Resolution {
    /// It runs `call`: approval, scheduling and metering apply to that tool, not to the proxy.
    Proxy { call: ToolCall, read_only: bool },
    /// It cannot run (unknown target, invalid arguments): the model gets `error` as the result
    /// and nobody is asked to approve it.
    Reject(String),
}

/// Execution backend. Implementations must be cheap to share (`Arc<dyn ToolExecutor>`).
#[async_trait]
pub trait ToolExecutor: Send + Sync {
    /// The tool catalog. Read **once** at agent construction and frozen.
    fn tools(&self) -> Vec<Arc<dyn Tool>>;

    /// For proxy tools, the call that `call` stands for. `None`: the call is what it says.
    /// Wrapping executors must forward this.
    fn resolve(&self, _call: &ToolCall) -> Option<Resolution> {
        None
    }

    /// Called once per batch of calls before any of them is resolved, approved or run: a
    /// backend that connects lazily (an MCP server) connects here, so that `resolve` sees it.
    /// Wrapping executors must forward this.
    async fn prepare(&self, _calls: &[ToolCall]) {}

    /// Executes a single call.
    async fn execute(&self, call: &ToolCall, ctx: ToolContext) -> Result<ToolOutput, ToolError>;
}

/// Tool catalog frozen at session start: sorted by name, immutable afterwards.
#[derive(Clone)]
pub struct FrozenToolset {
    definitions: Vec<ToolDefinition>,
    read_only: BTreeMap<String, bool>,
}

impl FrozenToolset {
    /// Snapshots `executor.tools()`, sorts by name and rejects duplicates.
    pub fn freeze(executor: &dyn ToolExecutor) -> Result<Self, AgentError> {
        let mut tools = executor.tools();
        tools.sort_by_key(|t| t.definition().name);
        let mut definitions = Vec::with_capacity(tools.len());
        let mut read_only = BTreeMap::new();
        for tool in tools {
            let def = tool.definition();
            if read_only
                .insert(def.name.clone(), tool.is_read_only())
                .is_some()
            {
                return Err(AgentError::InvalidConfig(format!(
                    "duplicate tool name: {}",
                    def.name
                )));
            }
            definitions.push(def);
        }
        Ok(Self {
            definitions,
            read_only,
        })
    }

    pub fn definitions(&self) -> &[ToolDefinition] {
        &self.definitions
    }

    /// Unknown tools are treated as not read-only (sequential).
    pub fn is_read_only(&self, name: &str) -> bool {
        self.read_only.get(name).copied().unwrap_or(false)
    }
}

/// A tool implemented in-process.
#[async_trait]
pub trait LocalTool: Tool {
    async fn run(&self, arguments: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError>;
}

/// [`ToolExecutor`] that dispatches to in-process [`LocalTool`]s by name.
#[derive(Default)]
pub struct LocalToolExecutor {
    tools: BTreeMap<String, Arc<dyn LocalTool>>,
}

impl LocalToolExecutor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_tool(mut self, tool: Arc<dyn LocalTool>) -> Self {
        self.tools.insert(tool.definition().name, tool);
        self
    }
}

#[async_trait]
impl ToolExecutor for LocalToolExecutor {
    fn tools(&self) -> Vec<Arc<dyn Tool>> {
        self.tools
            .values()
            .map(|t| Arc::clone(t) as Arc<dyn Tool>)
            .collect()
    }

    async fn execute(&self, call: &ToolCall, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let tool = self
            .tools
            .get(&call.name)
            .ok_or_else(|| ToolError::NotFound(call.name.clone()))?;
        tool.run(call.arguments.clone(), ctx).await
    }
}

#[cfg(test)]
mod coalesce_tests {
    use super::*;
    use std::sync::Mutex;

    type Got = Arc<Mutex<Vec<(String, String)>>>;

    fn collector() -> (Arc<CoalescedOutput>, Got) {
        let got = Arc::new(Mutex::new(Vec::new()));
        let g = Arc::clone(&got);
        let c = CoalescedOutput::new(move |s, d| g.lock().unwrap().push((s.into(), d.into())));
        (c, got)
    }

    #[tokio::test(start_paused = true)]
    async fn joins_small_chunks_until_the_timer_fires() {
        let (c, got) = collector();
        c.push("stdout", "a");
        c.push("stdout", "b");
        assert!(got.lock().unwrap().is_empty());
        tokio::time::sleep(CoalescedOutput::FLUSH_AFTER * 2).await;
        assert_eq!(*got.lock().unwrap(), vec![("stdout".into(), "ab".into())]);
    }

    #[tokio::test]
    async fn stream_switch_and_size_flush_immediately() {
        let (c, got) = collector();
        c.push("stdout", "out");
        c.push("stderr", "err");
        c.push("stderr", &"x".repeat(CoalescedOutput::MAX_BYTES));
        c.flush();
        let got = got.lock().unwrap();
        assert_eq!(got[0], ("stdout".into(), "out".into()));
        assert_eq!(got[1].0, "stderr");
        assert_eq!(got[1].1.len(), 3 + CoalescedOutput::MAX_BYTES);
        assert_eq!(got.len(), 2);
    }
}
