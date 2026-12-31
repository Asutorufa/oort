import type { ReasoningName } from "../../lib/reasoning";
import type {
  ApprovalPolicy,
  Citation,
  ContentPart,
  LoopError,
  Message,
  Phase,
  ReasoningEffort,
  Role,
  ServerToolConfig,
  SessionMeta,
  SessionMode,
  SessionSettings,
  SessionStatus,
  TerminalInfo,
  ToolCall,
  ToolDefinition,
  ToolResult,
  Usage,
  Vendor,
  SessionAutomation,
  SessionBot,
} from "./core";
import type { PlanStep, StickerMeta, Visuals, WidgetSpec } from "./config";

export interface RawMessage {
  seq: number;
  role: Role;
  content: ContentPart[];
  usage: Usage | null;
  thinking_ms?: number;
  /** A note of something the bot sent by itself (#293), which has the user role. */
  tag?: { source: "proactive_outreach"; text: string };
}

export interface RequestSummary {
  model: string | null;
  messages: number;
  tools: number;
  bytes: number;
  max_tokens: number | null;
  breakpoints: ({ type: "tools_and_system" } | { type: "after_message"; index: number })[];
  hash: { system: string; tools: string; messages: string; full: string };
}

export interface TurnUsage {
  turn: number;
  seq: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_creation_tokens: number;
  prompt_tokens: number;
  cache_hit_rate: number;
  ttft_ms: number | null;
  latency_ms: number | null;
  request: RequestSummary | null;
  server_tool_calls?: number;
}

export interface Checkpoint {
  epoch: number;
  up_to_seq: number;
  summary: Message;
}

interface NoticeRecord {
  id: string;
  /** Shown after this message; -1: before the first one. */
  after_seq: number;
  level: "info" | "warning";
  message: string;
  created_at: number;
}

/** Something shown between the messages. It is stored, but the model never sees it. */
export type SessionNotice =
  /** The words of an external agent. */
  | (NoticeRecord & { kind: "notice"; meta?: undefined })
  /** The provider refused the chosen thinking level, and another was used. */
  | (NoticeRecord & { kind: "thinking_adjusted"; meta?: { asked: ReasoningName; sent: ReasoningName } });

export interface HistoryWindow {
  /** Seq of the first message held. */
  oldest_seq: number;
  total_count: number;
  has_more: boolean;
}

/** `GET /sessions/:id/messages`. */
export interface MessagePage extends HistoryWindow {
  messages: RawMessage[];
  per_turn: TurnUsage[];
}

/** Sums over every call of the session, whatever part of the history is held. */
export interface UsageTotal {
  calls: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_creation_tokens: number;
  prompt_tokens: number;
}

export interface CanvasLiveFileSummary {
  path: string;
  root?: string;
}

export interface CanvasVersionSummary {
  version: number;
  call_id: string;
  seq: number;
  title: string;
  kind: string;
  patched: boolean;
  patch_count: number;
  failed_patches: number;
  live?: CanvasLiveFileSummary;
}

export interface CanvasDocumentSummary {
  id: string;
  title: string;
  kind: string;
  versions: CanvasVersionSummary[];
  latest_seq: number;
}

export interface CanvasContentResponse {
  id: string;
  call_id: string;
  version: number;
  title: string;
  kind: string;
  content: string;
  patched: boolean;
  patch_count: number;
  failed_patches: number;
}

export interface SessionDetail extends SessionMeta {
  /** A private chat (#278): kept in memory only. */
  ephemeral: boolean;
  active: boolean;
  /** The Named Bot the session talks to (#256). */
  bot?: SessionBot;
  /** The schedule or trigger whose run this chat is (#53, #205). */
  automation?: SessionAutomation;
  last_error?: LoopError | null;
  /** What requests use: the session's level, or the provider's when it is `default`. */
  effective_reasoning_effort?: ReasoningEffort;
  /** Vendor of this session's provider. */
  provider_vendor?: Vendor;
  /** Effective provider-hosted server tools (session override or provider defaults). */
  effective_server_tools?: ServerToolConfig;
  settings: SessionSettings;
  phase: Phase;
  system_prompt: string;
  tools: ToolDefinition[];
  /** The agent can open attached files that are not sent to the model (#270). */
  can_open_files?: boolean;
  pending_approvals: PendingApproval[];
  pending_steers: number;
  /** The text of the queued messages, oldest first. */
  queued?: string[];
  loaded_skills: string[];
  /** The whole history, or its latest part (see `history`). */
  raw: RawMessage[];
  history: HistoryWindow;
  /** Latest `update_plan` steps, which a windowed `raw` may not include. */
  plan: PlanStep[] | null;
  /** Metadata of all canvases across the whole history, which a windowed `raw` may not include. */
  canvases?: CanvasDocumentSummary[];
  checkpoints: Checkpoint[];
  /** Those of the whole history, in the order they are shown. */
  notices: SessionNotice[];
  /** `messages` is empty in a windowed response. */
  active_view: { from_seq: number; messages: Message[] };
  usage: {
    ledger: { total_input_tokens: number; total_output_tokens: number; llm_calls: number; last: Usage | null };
    /** The calls that produced the messages in `raw`. */
    per_turn: TurnUsage[];
    total: UsageTotal;
    cache_hit_rate: number;
  };
  context: { tokens: number | null; max_tokens: number; compaction_threshold: number };
  /** What fills the context window, as of the latest call. */
  context_breakdown?: ContextBreakdown | null;
  /** The external ACP agent driving the session (#118); absent for native sessions. */
  acp?: import("../acp").AcpSessionView;
  /** Where the session stands in handoffs (#200); absent when it never took part in one. */
  handoff?: import("../handoff").HandoffView;
}

export type ContextCategoryId =
  | "messages"
  | "tool_results"
  | "project_instructions"
  | "system_prompt"
  | "skills"
  | "builtin_tools"
  | "mcp_tools";

export interface NamedTokenUsage {
  name: string;
  tokens: number;
  count: number;
}

export interface ProjectInstructionsMeta {
  frozen_count: number;
  lazy_count: number;
  total_bytes?: number | null;
  max_bytes?: number | null;
  truncated?: string[];
  deduplicated?: string[];
}

export interface ContextBreakdown {
  context_window: number;
  used_tokens: number;
  /** No billed count exists yet (no call, or just compacted). */
  estimated: boolean;
  auto_compact_buffer: number;
  free_tokens: number;
  delta_since_prev_turn: number | null;
  updated_at: number;
  categories: { id: ContextCategoryId; tokens: number; count: number }[];
  mcp_servers: NamedTokenUsage[];
  skills: NamedTokenUsage[];
  top_tool_results: NamedTokenUsage[];
  project_instructions?: NamedTokenUsage[];
  project_instructions_meta?: ProjectInstructionsMeta | null;
}

export interface LlmCallStats {
  turn: number;
  seq: number;
  ttft_ms: number | null;
  latency_ms: number;
  usage: Usage | null;
  request: RequestSummary;
}

export type AgentEvent =
  | { event: "turn_started"; turn: number }
  /** `block_id` is `<message seq>:<kind>`, where the block will sit in history. */
  | { event: "text_delta"; step_index: number; block_id: string; delta: string }
  | { event: "thinking_delta"; step_index: number; block_id: string; delta: string }
  | { event: "thinking_end"; block_id: string; duration_ms: number }
  | { event: "server_tool_use"; block_id: string; id: string; name: string; action?: string | null; input: unknown }
  | { event: "server_tool_result"; block_id: string; tool_use_id: string; name: string; summary: string; is_error: boolean }
  | { event: "citation"; block_id: string; citation: Citation }
  /** Argument text of a call the model is still writing (`block_id` is `<message seq>:tool`). */
  | { event: "tool_args_delta"; block_id: string; call_id: string; name: string; delta: string }
  /** A plain tool call the model is writing: no arguments, only its target and size so far. */
  | { event: "tool_call_draft"; block_id: string; call_id: string; name: string; target?: [string, string]; args_bytes: number }
  | { event: "assistant_message"; message: Message }
  | { event: "tool_started"; call: ToolCall }
  | { event: "tool_output_delta"; call_id: string; stream: string; delta: string }
  | { event: "tool_finished"; result: ToolResult }
  | { event: "tool_output_truncated"; call_id: string; name: string; original_bytes: number; sent_bytes: number; output_id?: string }
  | { event: "approval_required"; calls: ToolCall[] }
  | {
      event: "approval_evaluated";
      call_id: string;
      tool_name: string;
      target: string;
      decision: string;
      source: string;
      matched_rule_id?: string;
      reason?: string;
      latency_ms: number;
    }
  | { event: "steer_queued"; text: string }
  | { event: "steer_applied"; count: number }
  | { event: "steer_injected"; text: string }
  | { event: "interrupted"; during: string }
  | { event: "compaction_started" }
  /** Live output of the summary being written; external agents send none. */
  | { event: "compaction_delta"; kind: "thinking" | "text"; delta: string }
  | { event: "compaction_skipped" }
  | { event: "compacted"; up_to_index: number; epoch: number }
  | { event: "usage"; usage: Usage }
  | { event: "llm_call"; stats: LlmCallStats }
  | { event: "subagent"; tool_call_id: string; sub_session_id: string; profile: string; inner: AgentEvent }
  | { event: "plan_updated"; steps: PlanStep[] }
  | { event: "title_updated"; session_id: string; title: string }
  | { event: "acp_state_updated"; state: Record<string, unknown> }
  | { event: "waiting"; info?: WaitingInfo | null }
  | { event: "phase_changed"; phase: string }
  | ({ event: "notice" } & SessionNotice)
  /** A running tool (an MCP server) asks the user something; answered via `sessions.answerElicitation`. */
  | { event: "elicitation_requested"; call_id: string; request_id: string; request: ElicitationRequest }
  | { event: "elicitation_resolved"; request_id: string }
  | { event: "completed" }
  | { event: "halted"; reason: string };

/** A question of a running tool (MCP `elicitation/create`). */
export type ElicitationRequest =
  | { source: string; message: string; mode: "form"; schema: Record<string, unknown> }
  | { source: string; message: string; mode: "url"; url: string; elicitation_id?: string };

export interface LiveElicitation {
  call_id: string;
  request_id: string;
  request: ElicitationRequest;
}

export type WaitingKind = "starting_mcp" | "connecting_acp" | "reviewing_approval" | "retrying";

export interface WaitingInfo {
  kind: WaitingKind;
  target?: string;
}

/** The summary being written: the end of its output, and ages rather than times. */
export interface LiveCompactionWire {
  elapsed_ms: number;
  last_delta_age_ms: number | null;
  thinking: string;
  text: string;
  total_chars: number;
  /** The reasoning part of `total_chars`. */
  thinking_chars: number;
  truncated: boolean;
}

/** In-progress (uncommitted) part of the current turn, as the server tracks it. */
export interface LiveTurnWire {
  turn: number | null;
  text: string;
  thinking: string;
  text_block: string | null;
  thinking_block: string | null;
  thinking_ms: number | null;
  thinking_elapsed_ms: number | null;
  running_tools: ToolCall[];
  tool_drafts?: { call_id: string; name: string; arguments: string }[];
  drafting?: { call_id: string; name: string; target?: [string, string]; args_bytes: number }[];
  draft_block?: string;
  tool_outputs?: Record<string, string>;
  compacting?: boolean;
  compaction?: LiveCompactionWire;
  waiting?: WaitingInfo | null;
  elicitations?: LiveElicitation[];
}

export type Envelope =
  | {
      kind: "hello";
      seq: number;
      boot: string;
      resumed: boolean;
      status: SessionStatus;
      active: boolean;
      live: LiveTurnWire;
    }
  | { kind: "agent"; seq: number; event: AgentEvent }
  | { kind: "loop_exited"; seq: number; error: string | null }
  | { kind: "widget"; seq: number; call_id: string; widget: WidgetSpec }
  | { kind: "session_updated"; seq: number; title: string; approval_policy: ApprovalPolicy }
  | { kind: "session_mode_changed"; seq: number; mode: SessionMode }
  | { kind: "terminal_updated"; seq: number; terminal: TerminalInfo; removed?: boolean }
  | { kind: "deleted"; seq: number }
  | { kind: "lagged"; skipped: number };

export interface CreateSessionRequest {
  /** A private chat (#278): kept in memory only and erased soon after its page closes. */
  ephemeral?: boolean;
  /** Runs the session on this external ACP agent (#118) instead of Oort's own loop. */
  acp_agent_id?: string;
  /** Initial ACP config options (model, thought_level, etc.) applied when the agent starts. */
  acp_config?: Record<string, string | boolean>;
  /** Initial ACP mode; omitted: the agent's `default_mode`. */
  acp_mode?: string;
  visuals?: Visuals;
  preset_id?: string;
  reasoning_effort?: ReasoningEffort;
  provider_id?: string;
  model?: string;
  mcp_server_ids?: string[];
  builtin_tools?: boolean;
  system_prompt?: string;
  approval_policy?: ApprovalPolicy;
  session_mode?: SessionMode;
  max_context_tokens?: number;
  title?: string;
  message?: string;
  attachment_ids?: string[];
  mentioned_files?: string[];
  skill_ids?: string[];
  widgets?: boolean;
  builtin_groups?: string[];
  workspace_root?: string;
  /** `workspace_root` is a path on this SSH host (#100). */
  workspace_ssh_host_id?: string | null;
  /** `workspace_root` is a path on this remote node (#322). */
  remote_node_id?: string | null;
  project_id?: string | null;
  /** `"worktree"` isolates the session in its own Git worktree and branch (#106). */
  isolation?: "worktree" | "none";
  /** Branch the worktree starts from (default: the current branch). */
  worktree_base_ref?: string;
  /** Project root alias to isolate (default: the primary local root). */
  worktree_root?: string;
  /** Sticker packs the AI may use (#45); omitted: the preset's, else every AI-enabled pack. */
  sticker_packs?: string[];
  kind?: string;
  trigger_mode?: string;
}

export interface InvokedSkill {
  name: string;
  arguments?: string;
}

export type InputRequest =
  | { type: "steer"; text: string; attachment_ids?: string[]; invoked_skills?: InvokedSkill[]; mentioned_files?: string[] }
  | { type: "interrupt"; text: string; attachment_ids?: string[]; invoked_skills?: InvokedSkill[]; mentioned_files?: string[] }
  | { type: "approval"; call_id: string; decision: "approve" }
  | { type: "approval"; call_id: string; decision: "deny"; reason: string }
  | { type: "approval"; call_id: string; decision: "answer"; content: string }
  | { type: "compact" };

/** Preview attached to a pending call (what the approval card shows). */
export type ApprovalPreview =
  | {
      /** `save_bot` (#256): the bot as it would be, the prompt diff and widened permissions. */
      kind: "bot";
      bot_id: string;
      exists: boolean;
      display_name: string;
      old_display_name: string | null;
      bio: string;
      avatar_kind: "emoji" | "icon" | "image" | null;
      avatar_ref: string | null;
      system_prompt: string;
      prompt_diff: string | null;
      memory_scope: "global" | "bot_only" | "custom";
      allowed_tools: string[] | null;
      allowed_mcp_servers: string[] | null;
      /** How its chats look (#309), now and before; `null`: as the app. */
      accent: string | null;
      old_accent: string | null;
      chat_scene: string | null;
      old_chat_scene: string | null;
      /** The new page of its own scene; `null` when it does not change. */
      scene_html: string | null;
      scene_removed: boolean;
      /** `tool:<group>`, `app:<server>`, `memory:<scope>`; `*` lifts a cap. */
      widened: string[];
    }
  | {
      /** `save_plugin` (#43). */
      kind: "plugin";
      plugin_id: string;
      name: string | null;
      exists: boolean;
      dir: string;
      valid: boolean;
      error: string | null;
      commands: { section: string; command: string; note: string; status: "added" | "changed" | "unchanged" }[];
      files: { path: string; status: "added" | "modified"; lines: number; old: string | null; new: string }[];
    }
  | { kind: "diff"; path: string; created: boolean; diff: string; ssh_host?: string | null; remote_node?: string | null; root_display?: string | null }
  | {
      kind: "command";
      command: string;
      cwd: string | null;
      timeout_secs: number;
      background?: boolean;
      /** Alias of the root the command runs in (multi-root workspaces). */
      root?: string | null;
      /** The command runs on this SSH host (#100); `cwd` is then `ssh://host/path`. */
      ssh_host?: string | null;
      /** The command runs on this remote node (#322). */
      remote_node?: string | null;
      /** How the command would run under the OS sandbox (#103). */
      sandbox?: { sandboxed: boolean; enabled: boolean; driver: string; network: "offline" | "network" | "domains" | "unsandboxed"; domains?: string[]; reason?: string };
    }
  | { kind: "skill"; update: boolean; name: string; description: string; body: string; tags: string[]; argument_hint: string | null; execution_mode: string; diff: string | null; tools_added: string[]; tools_removed: string[]; overrides_file?: string }
  | {
      kind: "sticker_pack";
      pack: string;
      exists: boolean;
      builtin: boolean;
      name: string | null;
      files: { path: string; id: string; replaces: boolean; label: string | null; emoji: string | null }[];
      telegram: string | null;
      remove: string[];
      enabled: boolean | null;
      ai_enabled: boolean | null;
      delete: boolean;
      sticker_count: number | null;
    }
  | {
      kind: "sticker";
      pack: string;
      id: string;
      exists: boolean;
      path: string | null;
      delete: boolean;
      before: StickerMeta | null;
      after: StickerMeta;
      starred: boolean | null;
      updated_at: number | null;
    }
  | { kind: "mcp_server"; name: string; transport: string; url: string | null; command: string | null; args: string[]; env: Record<string, string>; headers: Record<string, string> }
  | { kind: "error"; error: string; path?: string; ssh_host?: string | null; remote_node?: string | null; root_display?: string | null }
  | { kind: "acp" }
  /** A `propose_plan` call (#201): its version, and the one the user sent back. */
  | ({ kind?: undefined } & import("../../lib/plan").PlanPreview);

export interface PendingApproval {
  call: ToolCall;
  reason: string;
  /** `approval` (approve / deny) or `input` (answer). */
  kind: "approval" | "input";
  preview?: ApprovalPreview;
}

// ----- providers -----------------------------------------------------------------------------
