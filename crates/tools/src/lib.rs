//! Builtin tools: capabilities tied to oort's own state (configuration, memories, the current
//! session's plan and questions) plus a few general-purpose hands. Domain tools stay in MCP.

pub mod builtin;
pub mod instructions;
pub mod node;
pub mod remote;
pub mod sandboxing;
pub mod ssh;
pub mod terminal_backend;
pub mod terminal_text;
pub mod workspace_backend;
pub mod worktree;

pub use builtin::bg_tasks::{BackgroundTaskManager, BgTaskRead, BgTaskSummary};
pub use builtin::images::LocalImageReader;
pub use builtin::propose_plan::{ProposedPlan, ProposedStep};
pub use builtin::{
    ALWAYS_ASK, ASK_USER, BuiltinContext, Group, PROPOSE_PLAN, PlanSink, executor, preview,
};
pub use instructions::{
    DEFAULT_INSTRUCTION_FILES, DEFAULT_MAX_BYTES_PER_ROOT, DEFAULT_MAX_TOTAL_BYTES,
    DiscoveredInstructionFile, DiscoveryOptions, DiscoveryReport, InstructionRootSpec,
    InstructionStatus, NestedInstructionTracker, default_global_agents_path,
    discover_project_instructions,
};
pub use node::NodeWorkspaceBackend;
pub use oort_sandbox;
pub use remote::{RemoteFile, RemoteRoot};
pub use sandboxing::PreparedSandbox;
pub use ssh::{SshTarget, SshWorkspaceBackend, StrictHostKey};
pub use terminal_backend::{
    CommandExitStatus, CommandOrigin, CommandPtySpec, CommandTerminalBackend, ManagedCommandHandle,
    RemotePty,
};
pub use terminal_text::{normalize_pty_output, truncate_from_start};
pub use workspace_backend::write_local_atomic;
pub use workspace_backend::{
    GrepRequest, GrepResult, LocalWorkspaceBackend, NamedRoot, PlannedFileChange, RemoteHost,
    TextEdit, WorkspaceBackend, WorkspaceSet,
};
