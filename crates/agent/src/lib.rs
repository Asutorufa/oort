//! Provider-agnostic LLM agent loop built on `oort-llm`.
//!
//! Layers (all I/O behind `Arc<dyn Trait>` or channels):
//! - [`ModelClient`]: streaming LLM boundary (blanket-implemented for every `oort_llm::LlmClient`).
//! - [`Tool`] / [`ToolExecutor`]: tool schemas vs. the environment that runs them.
//! - [`ContextManager`] / [`Compactor`]: append-only history → request view, epoch compaction.
//! - [`LoopHook`]: middleware (budgets, max turns, approval policy, tracing).
//!
//! The engine ([`Agent::step`] / [`Agent::run_loop`]) is a state machine over a serializable
//! [`AgentState`], fed by [`LoopInput`]s through an [`Inbox`] and reporting [`AgentEvent`]s.
//!
//! # Prefix-cache invariants
//! - History is append-only; dynamic information is appended at the tail as `Role::User`.
//! - Tools are sorted by name and frozen at build time; all JSON uses ordered maps.
//! - No sliding window: context reduction only happens via epoch compaction.

pub mod breakdown;
pub mod compact;
pub mod composite;
pub mod config_store;
pub mod context;
pub mod engine;
pub mod error;
pub mod hook;
pub mod io;
pub mod memory_store;
pub mod metrics;
pub mod model;
pub mod output;
pub mod private;
pub mod prompter;
pub mod secret;
pub mod session_list;
pub mod skill_inject;
pub mod state;
pub mod store;
mod stream;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod tool;

pub use breakdown::{
    BreakdownInput, CALL_MCP_TOOL, ContextBreakdown, ContextCategory, ContextCategoryUsage,
    MCP_PROXY_ITEM, McpPrefix, NamedTokenUsage, SEARCH_MCP_TOOLS,
};
pub use compact::{
    CompactionInput, CompactionPolicy, Compactor, LlmCompactor, NoopCompactor, RuleBasedCompactor,
    UsageAccounting,
};
pub use composite::{CompositeBuilder, CompositeToolExecutor, Namespace, PinnedToolExecutor};
pub use config_store::{
    ApprovalPolicyKind, AutoRetry, BotProfile, ConfigStore, McpAuth, McpServerRecord,
    McpTransportKind, MemoryAuthor, MemoryCategory, MemoryHit, MemoryQuery, MemoryReader,
    MemoryRecord, MemoryScope, MemoryStore, MemoryVisibility, OAuthClientSource, OAuthStatus,
    OAuthTokenRecord, OAuthTokenStore, PresetRecord, PromptCacheTtl, ProviderDefaults,
    ProviderKind, ProviderRecord, ReasoningEffort, ServiceTierChoice, SessionMode, SkillAuthor,
    SkillExecutionMode, SkillInvocation, SkillRecord, SkillSettings, SkillStore, Visuals,
    WorkspaceRootSpec,
};
pub use context::{
    ContextManager, DefaultContextManager, LiveModel, LiveServerTools, LiveThinking, RequestParams,
    TitleRequest,
};
pub use engine::{Agent, AgentBuilder, INTERRUPTED_TOOL_RESULT, StepOutcome};
pub use error::AgentError;
pub use hook::{
    ApprovalPolicy, BeforeLlm, HookAction, HookChain, LoopHook, MaxTurns, TokenBudget, TracingHook,
};
pub use io::{
    AgentEvent, ApprovalDecision, CompactionDeltaKind, EventSink, Inbox, InterruptPoint, LoopInput,
    NoticeLevel, PhaseKind, PlanStatus, PlanStep, SessionNotice, WaitingInfo, WaitingKind,
};
pub use metrics::{LlmCallStats, RequestHashes, RequestSummary};
pub use model::{ModelClient, RetryingModel};
/// Unified IR content block (re-exported from `oort-llm`).
pub use oort_llm::{
    Citation, ContentPart as ContentBlock, FileSearchToolConfig, ServerToolConfig, Vendor,
    WebSearchToolConfig,
};
pub use output::{OutputGuard, OutputLimits, READ_TOOL_OUTPUT, ReadToolOutput};
pub use private::{PRIVATE_SESSION_PREFIX, is_private_session};
pub use prompter::{
    ElicitationKind, ElicitationRequest, ElicitationResponse, SharedPrompter, UserPrompter,
};
pub use session_list::{
    ProjectFilter, SessionCursor, SessionGrouping, SessionGroups, SessionGroupsQuery,
    SessionListQuery, SessionPage,
};
pub use state::{AgentState, CompactionCheckpoint, Phase, StateParts, ToolDecision, UsageLedger};
pub use store::{
    HandoffStatus, HandoffWorktreeMode, HistoryMessage, HistorySearchHit, HistorySearchQuery,
    HistorySearchScope, Lineage, NewSession, PendingCalls, PersistenceHook, PrefixUpdate,
    SessionId, SessionJournal, SessionMeta, SessionSearchHit, SessionSnapshot, SessionStatus,
    SessionStore, StepDelta, StoreError, StoredSession, TitleSource, ToolOutputBlob,
    ToolOutputBlobStore, WorktreeBinding,
};
pub use tool::{
    CoalescedOutput, FrozenToolset, INVALID_ARGUMENTS_KEY, LocalTool, LocalToolExecutor,
    Resolution, Tool, ToolContext, ToolError, ToolExecutor, ToolFile, ToolOutput, ToolOutputSink,
};

#[cfg(test)]
mod tests;
