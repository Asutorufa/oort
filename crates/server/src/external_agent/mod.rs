//! Backend-agnostic external-agent layer (#176).
//!
//! Houses the shared driver contract (`driver`), normalized upward event stream (`events`),
//! live connection pool (`runtime`), session runner (`runner`), client-side workspace `fs/*`
//! handlers (`fs`), prompt block builder (`prompt`), agent-owned terminal accumulator
//! (`agent_term`), usage ledger booking (`usage`), and the channel of persistent instructions
//! (`instructions`).
//!
//! This module has zero dependency on any specific wire protocol (such as `oort_acp`):
//! protocol adapters like `crate::acp` implement [`ExternalSession`] and [`ExternalConnector`]
//! and translate their wire events into [`ExternalEvent`].

mod agent_term;
pub mod bridge_auth;
pub mod defaults;
pub mod driver;
pub mod events;
mod fs;
pub mod instructions;
mod prompt;
pub mod runner;
pub mod runtime;
pub mod usage;

pub use bridge_auth::{
    BridgeAuthStore, BridgeGrant, BridgeScopes, BridgeSessionContext, MAX_SESSION_SPAWN_DEPTH,
    TargetScope,
};
pub use driver::{
    ExternalCapabilities, ExternalConfigChoice, ExternalConfigKind, ExternalConfigOption,
    ExternalConfigValue, ExternalDriverError, ExternalInputBlock, ExternalModeInfo,
    ExternalModeState, ExternalPromptCapabilities, ExternalSession, ExternalSteerOutcome,
    ExternalStopReason, ExternalTurnOutcome, ExternalTurnUsage, GoalAction, GoalActionKind,
    GoalCapability, GoalSnapshot, GoalStatus,
};
pub use events::{
    ExternalCredits, ExternalElicitationAction, ExternalElicitationMode,
    ExternalElicitationRequest, ExternalEvent, ExternalFsReadRequest, ExternalFsWriteRequest,
    ExternalPermissionChoice, ExternalPermissionKind, ExternalPermissionOption,
    ExternalPermissionOutcome, ExternalPermissionRequest, ExternalPlanEntry, ExternalPlanStatus,
    ExternalRateLimitWindow, ExternalRateLimits, ExternalSessionInfoUpdate,
    ExternalTerminalCreateRequest, ExternalTerminalExitStatus, ExternalTerminalKillRequest,
    ExternalTerminalOutput, ExternalTerminalOutputRequest, ExternalTerminalReleaseRequest,
    ExternalTerminalWaitForExitRequest, ExternalToolCall, ExternalToolCallUpdate,
    ExternalToolContent, ExternalToolKind, ExternalToolLocation, ExternalToolStatus,
    ExternalUpdate, ExternalUsageUpdate,
};
pub use runner::Runner;
pub use runtime::{
    BusyGuard, ExternalConnector, ExternalRuntime, InfoChange, LiveConn, LiveState, Opened,
};
