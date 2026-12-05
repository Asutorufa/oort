//! Serializable agent state: the single source of truth for a session.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use oort_llm::{ContentPart, Message, Role, ToolCall, ToolDefinition, Usage};
use serde::{Deserialize, Serialize};

use crate::error::AgentError;

/// Hook / human decision for a single tool call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum ToolDecision {
    Approve,
    Deny {
        reason: String,
    },
    NeedHumanApproval {
        reason: String,
    },
    /// The call asks the user something (e.g. `ask_user`): it waits like an approval, and the
    /// user's answer becomes its result instead of executing it.
    NeedUserInput {
        reason: String,
    },
    /// Resolved [`ToolDecision::NeedUserInput`]: the answer is the tool result.
    Answered {
        content: String,
    },
    /// A call that cannot run (see [`crate::Resolution::Reject`]): `error` is its result.
    Rejected {
        error: String,
    },
}

impl ToolDecision {
    /// Waiting for a human (approval or answer).
    pub fn is_pending(&self) -> bool {
        matches!(
            self,
            Self::NeedHumanApproval { .. } | Self::NeedUserInput { .. }
        )
    }
}

/// Where the state machine currently is. Each [`crate::Agent::step`] advances it by one transition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum Phase {
    /// The next step calls the LLM. Invariant: history has no unresolved tool calls.
    Ready,
    /// The last assistant message requested these tools; hooks have not run yet.
    ToolsPending { calls: Vec<ToolCall> },
    /// Some calls need a human decision. `decisions` is keyed by `tool_call_id`.
    AwaitingApproval {
        calls: Vec<ToolCall>,
        decisions: BTreeMap<String, ToolDecision>,
    },
    /// The model finished its turn; waiting for new input.
    Idle,
    /// Stopped by a hook (budget, max turns, …). Terminal.
    Halted { reason: String },
}

/// Result of an epoch compaction: `messages[..up_to_index]` are represented by `summary_message`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompactionCheckpoint {
    pub up_to_index: usize,
    pub summary_message: Message,
}

/// Cumulative token accounting.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageLedger {
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub llm_calls: u64,
    /// Usage of the most recent LLM response in the current epoch (`None` right after compaction).
    pub last: Option<Usage>,
}

impl UsageLedger {
    pub fn total_tokens(&self) -> u64 {
        self.total_input_tokens + self.total_output_tokens
    }

    pub(crate) fn record(&mut self, usage: &Usage) {
        self.total_input_tokens += usage.input_tokens
            + usage.cache_read_tokens.unwrap_or(0)
            + usage.cache_creation_tokens.unwrap_or(0);
        self.total_output_tokens += usage.output_tokens;
        self.last = Some(usage.clone());
    }
}

/// Complete, serializable session state.
///
/// # Invariants
/// - `messages` and `checkpoints` are **append-only**: only `push_*` mutate them, never in place.
///   This keeps the raw history auditable and the request prefix byte-stable.
/// - `system_prompt` and `tool_snapshot` are frozen at session start.
/// - Whenever `phase` is `Ready` or `Idle`, every `ToolCall` in `messages` has a matching `ToolResult`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentState {
    system_prompt: String,
    tool_snapshot: Option<Vec<ToolDefinition>>,
    messages: Vec<Message>,
    checkpoints: Vec<CompactionCheckpoint>,
    pub phase: Phase,
    /// Soft-inserted user messages waiting for the next safe checkpoint.
    pub pending_steers: VecDeque<Message>,
    /// Manual compaction request (from `LoopInput::Compact`).
    pub compaction_requested: bool,
    /// Number of LLM turns started.
    pub turn: u32,
    pub usage: UsageLedger,
    /// Skills whose full body entered the history in the current epoch (explicit invocation).
    /// Cleared by compaction (the bodies may have been summarized away).
    pub loaded_skills: BTreeSet<String>,
}

impl AgentState {
    /// Creates a new session. If `initial` is non-empty the agent starts `Ready`, otherwise `Idle`.
    pub fn new(system_prompt: impl Into<String>, initial: Vec<Message>) -> Self {
        let phase = if initial.is_empty() {
            Phase::Idle
        } else {
            Phase::Ready
        };
        Self {
            system_prompt: system_prompt.into(),
            tool_snapshot: None,
            messages: initial,
            checkpoints: Vec::new(),
            phase,
            pending_steers: VecDeque::new(),
            loaded_skills: BTreeSet::new(),
            compaction_requested: false,
            turn: 0,
            usage: UsageLedger::default(),
        }
    }

    /// Like [`Self::new`], with the tool catalog frozen up front. Useful when the state must be
    /// stored (to obtain a session id) before the agent that persists it is built.
    pub fn with_tools(
        system_prompt: impl Into<String>,
        initial: Vec<Message>,
        tools: &crate::tool::FrozenToolset,
    ) -> Self {
        let mut state = Self::new(system_prompt, initial);
        state.tool_snapshot = Some(tools.definitions().to_vec());
        state
    }

    pub fn system_prompt(&self) -> &str {
        &self.system_prompt
    }

    /// Raw, never-compacted history.
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    pub fn checkpoints(&self) -> &[CompactionCheckpoint] {
        &self.checkpoints
    }

    pub fn latest_checkpoint(&self) -> Option<&CompactionCheckpoint> {
        self.checkpoints.last()
    }

    /// Usage of the latest LLM call in the current epoch when it reflects a single context window.
    ///
    /// Returns `None` before the first call, right after compaction, or when the latest assistant
    /// message executed provider server tools whose billed `input_tokens` is cumulative across the
    /// provider's internal tool loop (e.g. Anthropic `web_search` / `web_fetch` and OpenAI
    /// Responses `web_search_call`). Gemini reports single-request `promptTokenCount` separately
    /// from internal tool usage, so Gemini server-tool turns remain valid calibration points.
    pub fn last_context_usage(&self) -> Option<&Usage> {
        let last = self.usage.last.as_ref()?;
        let last_assistant = self
            .messages
            .iter()
            .rev()
            .find(|m| m.role == oort_llm::Role::Assistant);
        if last_assistant.is_some_and(has_cumulative_server_tool_use) {
            return None;
        }
        Some(last)
    }

    /// The messages the LLM sees: `[latest_summary?, messages[up_to_index..]]`.
    pub fn active_view(&self) -> Vec<Message> {
        let (summary, start) = match self.latest_checkpoint() {
            Some(cp) => (Some(cp.summary_message.clone()), cp.up_to_index),
            None => (None, 0),
        };
        let mut view: Vec<Message> = summary.into_iter().collect();
        view.extend_from_slice(&self.messages[start..]);
        view
    }

    pub fn tool_snapshot(&self) -> Option<&[ToolDefinition]> {
        self.tool_snapshot.as_deref()
    }

    /// Appends to the tail of the history. `Role::System` is rewritten to `Role::User`
    /// because system messages are merged into the system prompt by provider adapters,
    /// which would mutate the cached prefix.
    pub(crate) fn push_message(&mut self, mut message: Message) {
        if message.role == Role::System {
            message.role = Role::User;
        }
        self.messages.push(message);
    }

    /// Appends a message produced outside the engine, by a host that runs an external agent
    /// runtime (an ACP agent, #118) and keeps its transcript in the same history. The caller
    /// keeps the invariants: tool calls are followed by their results before the phase is
    /// `Ready` / `Idle` again.
    pub fn append_external(&mut self, message: Message) {
        self.push_message(message);
    }

    /// A state with an empty, frozen tool catalog (for hosts whose agent brings its own tools).
    pub fn without_tools(system_prompt: impl Into<String>, initial: Vec<Message>) -> Self {
        let mut state = Self::new(system_prompt, initial);
        state.tool_snapshot = Some(Vec::new());
        state
    }

    pub(crate) fn push_checkpoint(&mut self, checkpoint: CompactionCheckpoint) {
        let prev = self.latest_checkpoint().map_or(0, |c| c.up_to_index);
        assert!(
            checkpoint.up_to_index > prev && checkpoint.up_to_index <= self.messages.len(),
            "compaction checkpoints must advance monotonically within the history"
        );
        debug_assert!(crate::compact::is_turn_boundary(
            &self.messages,
            checkpoint.up_to_index
        ));
        self.checkpoints.push(checkpoint);
    }

    /// Decomposes the state into its parts (for storage backends).
    pub fn into_parts(self) -> StateParts {
        StateParts {
            system_prompt: self.system_prompt,
            tool_snapshot: self.tool_snapshot,
            messages: self.messages,
            checkpoints: self.checkpoints,
            phase: self.phase,
            pending_steers: self.pending_steers,
            loaded_skills: self.loaded_skills,
            compaction_requested: self.compaction_requested,
            turn: self.turn,
            usage: self.usage,
        }
    }

    /// Rebuilds a state from stored parts, re-checking every invariant that `push_*` normally
    /// guarantees: no system messages in history, monotonic checkpoints on turn boundaries,
    /// and no unresolved tool calls while `Ready`/`Idle`.
    pub fn from_parts(parts: StateParts) -> Result<Self, AgentError> {
        let invalid = |m: String| Err(AgentError::InvalidState(m));
        if let Some(i) = parts.messages.iter().position(|m| m.role == Role::System) {
            return invalid(format!("message {i} has role system"));
        }
        let mut prev = 0;
        for (epoch, cp) in parts.checkpoints.iter().enumerate() {
            if cp.up_to_index <= prev || cp.up_to_index > parts.messages.len() {
                return invalid(format!("checkpoint {epoch} is not monotonic / in range"));
            }
            if !crate::compact::is_turn_boundary(&parts.messages, cp.up_to_index) {
                return invalid(format!("checkpoint {epoch} splits a tool exchange"));
            }
            prev = cp.up_to_index;
        }
        if matches!(parts.phase, Phase::Ready | Phase::Idle) && has_open_calls(&parts.messages) {
            return invalid("history has unresolved tool calls".into());
        }
        Ok(Self {
            system_prompt: parts.system_prompt,
            tool_snapshot: parts.tool_snapshot,
            messages: parts.messages,
            checkpoints: parts.checkpoints,
            phase: parts.phase,
            pending_steers: parts.pending_steers,
            loaded_skills: parts.loaded_skills,
            compaction_requested: parts.compaction_requested,
            turn: parts.turn,
            usage: parts.usage,
        })
    }

    /// Freezes the tool catalog on first use; afterwards verifies it is unchanged.
    pub(crate) fn bind_tools(&mut self, defs: &[ToolDefinition]) -> Result<(), AgentError> {
        match &self.tool_snapshot {
            None => {
                self.tool_snapshot = Some(defs.to_vec());
                Ok(())
            }
            Some(frozen) if frozen.as_slice() == defs => Ok(()),
            Some(frozen) => Err(AgentError::ToolCatalogMismatch(format!(
                "state has {:?}, executor has {:?}",
                frozen.iter().map(|t| &t.name).collect::<Vec<_>>(),
                defs.iter().map(|t| &t.name).collect::<Vec<_>>()
            ))),
        }
    }
}

/// All fields of an [`AgentState`], public for storage backends.
/// Rebuild with [`AgentState::from_parts`], which validates the invariants.
#[derive(Debug, Clone, PartialEq)]
pub struct StateParts {
    pub system_prompt: String,
    pub tool_snapshot: Option<Vec<ToolDefinition>>,
    pub messages: Vec<Message>,
    pub checkpoints: Vec<CompactionCheckpoint>,
    pub phase: Phase,
    pub pending_steers: VecDeque<Message>,
    pub compaction_requested: bool,
    pub turn: u32,
    pub usage: UsageLedger,
    pub loaded_skills: BTreeSet<String>,
}

fn has_open_calls(messages: &[Message]) -> bool {
    let mut open = std::collections::BTreeSet::new();
    for m in messages {
        open.extend(tool_call_ids(m));
        for id in tool_result_ids(m) {
            open.remove(id);
        }
    }
    !open.is_empty()
}

/// `true` if `message` includes any provider-executed server tool call.
pub fn has_server_tool_use(message: &Message) -> bool {
    message
        .content
        .iter()
        .any(|p| matches!(p, ContentPart::ServerToolUse { .. }))
}

/// `true` if a `ServerToolUse` part was produced by Gemini, whose `usageMetadata.promptTokenCount`
/// reports only the single request's prompt tokens rather than cumulative internal tool-loop input.
fn is_gemini_server_tool_use(part: &ContentPart) -> bool {
    let ContentPart::ServerToolUse {
        name,
        raw_provider_payload,
        ..
    } = part
    else {
        return false;
    };
    if raw_provider_payload
        .as_ref()
        .and_then(|v| v.as_object())
        .is_some_and(|obj| {
            obj.contains_key("toolCall")
                || obj.contains_key("executableCode")
                || obj.contains_key("webSearchQueries")
                || obj.contains_key("groundingChunks")
        })
    {
        return true;
    }
    matches!(name.as_str(), "google_search" | "url_context") || name.starts_with("GOOGLE_")
}

/// `true` if `message` includes provider-executed server tool calls whose billed `input_tokens`
/// is cumulative across the provider's internal tool loop (`web_search_call`, Anthropic
/// `web_search` / `web_fetch`, etc.), so their `input_tokens` does not represent one context
/// window. Excludes Gemini server tools, whose `promptTokenCount` is single-request.
pub fn has_cumulative_server_tool_use(message: &Message) -> bool {
    message
        .content
        .iter()
        .any(|p| matches!(p, ContentPart::ServerToolUse { .. }) && !is_gemini_server_tool_use(p))
}

/// Collects tool call ids from a message.
pub(crate) fn tool_call_ids(message: &Message) -> impl Iterator<Item = &str> {
    message.content.iter().filter_map(|p| match p {
        ContentPart::ToolCall(c) => Some(c.id.as_str()),
        _ => None,
    })
}

/// Collects tool result ids from a message.
pub(crate) fn tool_result_ids(message: &Message) -> impl Iterator<Item = &str> {
    message.content.iter().filter_map(|p| match p {
        ContentPart::ToolResult(r) => Some(r.tool_call_id.as_str()),
        _ => None,
    })
}
