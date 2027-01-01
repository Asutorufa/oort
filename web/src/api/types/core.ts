import type { Key } from "../../i18n";
import type { InvokedSkill } from "./session";
// Mirrors crates/server/src/{api,config_api}.rs and the serde shapes of oort-agent / oort-llm.

// ----- IR ------------------------------------------------------------------------------------

export type Role = "system" | "user" | "assistant" | "tool";

export interface ToolCall {
  id: string;
  name: string;
  arguments: unknown;
}

export interface ToolResult {
  tool_call_id: string;
  name?: string;
  content: string;
  is_error: boolean;
  /**
   * The canonical call the chat renders for this result, when it differs from the call as
   * recorded: an ACP agent's report of Oort's `render_widget` / `render_canvas` made through
   * the internal MCP bridge (its arguments may be wrapped, e.g. `{ server, tool, arguments }`).
   */
  ui_call?: UiCall;
  /** Pictures the tool showed the model (`view_image`, an image `web_fetch`, an MCP screenshot). */
  images?: ImageSource[];
}

export interface UiCall {
  name: string;
  arguments: unknown;
}

export type BuiltinVendor =
  | "openai"
  | "anthropic"
  | "gemini"
  | "deepseek"
  | "openrouter"
  | "qwen"
  | "ollama"
  | "zai"
  | "xai"
  | "minimax"
  | "kimi"
  | "opencode_zen"
  | "opencode_go"
  | "command_code"
  | "azure"
  | "cloudflare_workers_ai"
  | "custom";

/** A built-in vendor or a models.dev provider id. */
export type Vendor = BuiltinVendor | (string & {});

export interface WebSearchToolConfig {
  enabled: boolean;
  max_uses?: number | null;
  allowed_domains?: string[];
  blocked_domains?: string[];
  search_engine?: string | null;
}

export interface FileSearchToolConfig {
  enabled: boolean;
  vector_store_ids?: string[];
}

export interface ServerToolConfig {
  web_search?: WebSearchToolConfig | null;
  url_context?: boolean;
  code_execution?: boolean;
  file_search?: FileSearchToolConfig | null;
}

export interface Citation {
  url: string;
  title: string;
  snippet?: string | null;
  domain?: string | null;
  raw_provider_payload?: unknown;
}

export type ContentPart =
  | { kind: "text"; text: string; citations?: Citation[] }
  | { kind: "thinking"; thinking: string; signature?: string }
  | ({ kind: "tool_call" } & ToolCall)
  | ({ kind: "tool_result" } & ToolResult)
  | { kind: "server_tool_use"; id: string; name: string; action?: string | null; input: unknown; raw_provider_payload?: unknown }
  | { kind: "server_tool_result"; tool_use_id: string; name: string; summary: string; is_error: boolean; raw_provider_payload?: unknown }
  | { kind: "image"; source: ImageSource }
  | { kind: "document"; source: DocumentSource; filename?: string };

/** An uploaded image referenced by a message (the bytes stay on the server). */
export interface ImageAttachment {
  type: "attachment";
  attachment_id: string;
  media_type: string;
  filename?: string;
  width?: number;
  height?: number;
}

export type ImageSource = ImageAttachment | { type: "url"; url: string } | { type: "base64"; media_type: string; data: string };

export interface DocumentAttachment {
  type: "attachment";
  attachment_id: string;
  media_type: string;
  filename?: string;
  size_bytes?: number;
}

export type DocumentSource =
  | DocumentAttachment
  | { type: "url"; url: string; media_type?: string }
  | { type: "base64"; media_type: string; data: string }
  | { type: "file_id"; file_id: string; media_type?: string; size_bytes?: number };

export type SessionMentionMode = "summary" | "last_turn" | "recent_turns";

export interface SessionMentionCandidate {
  id: string;
  title: string;
  project_id?: string | null;
  updated_at: number;
  turn_count: number;
  has_summary: boolean;
  estimated_tokens_summary: number;
  estimated_tokens_last_turn: number;
  estimated_tokens_recent_turns: number;
}

export interface WorkspaceFileEntry {
  path: string;
  size_bytes: number;
  kind?: "file" | "mcp_resource" | "session" | "project_doc" | "library" | "context";
  root?: string | null;
  server?: string | null;
  uri?: string | null;
  mime_type?: string | null;
  description?: string | null;
  session?: SessionMentionCandidate | null;
  /** Indexed chunks when `kind === "project_doc"` (#109). */
  chunk_count?: number | null;
  /** An item of a plugin context provider when `kind === "context"` (#252). */
  context?: ContextMentionMeta | null;
}

/** What the `@` picker shows of a plugin context provider's item (#252). */
export interface ContextMentionMeta {
  prefix: string;
  label: string;
  title: string;
  subtitle?: string;
  icon?: string;
  badge?: string;
  token_estimate?: number;
}

/** `GET /sessions/:id/context-providers`: an `@prefix:` source of an active plugin (#252). */
export interface ContextProvider {
  prefix: string;
  label: string;
  description: string;
  icon?: string;
  plugin_id: string;
  provider_id: string;
}

/** `POST /sessions/:id/context/resolve`: one resolved snapshot (#252). */
export interface ResolvedContext {
  mention: string;
  prefix: string;
  label: string;
  ref: string;
  title: string;
  uri?: string;
  mime_type?: string;
  content: string;
  fetched_at: string;
  metadata?: unknown;
  truncated: boolean;
  redacted: number;
  token_estimate: number;
  cached: boolean;
}

export interface BgTaskSummary {
  task_id: string;
  command: string;
  cwd: string;
  status: string;
  exit_code: number | null;
  pid: number | null;
  started_at_ms: number;
  finished_at_ms: number | null;
  output_bytes: number;
}

export interface BgTaskRead {
  task_id: string;
  status: string;
  exit_code: number | null;
  offset: number;
  next_offset: number;
  total_bytes: number;
  truncated_before_offset: boolean;
  output: string;
}

export interface TerminalInfo {
  term_id: string;
  session_id: string;
  /** Root alias in a multi-root project ("" for a single root). */
  root: string;
  label: string;
  kind: "local" | "ssh" | "node";
  /** Origin of the PTY: user-opened shell, native `run_command`, or ACP `terminal/*` (#127). */
  origin: "shell" | "command" | "acp";
  tool_call_id?: string;
  command?: string;
  status: "running" | "exited";
  ssh_host?: string;
  /** Name of the remote node it runs on (#322). */
  remote_node?: string;
  cwd: string;
  program: string;
  cols: number;
  rows: number;
  created_at_ms: number;
  last_output_at_ms: number;
  running: boolean;
  exit_code?: number | null;
  signal?: string | null;
  interactive_lock: boolean;
  sandbox_driver?: string | null;
  aborted_by_user?: boolean;
  attached: number;
}

export interface TerminalConfig {
  max_terminals: number;
  max_per_session: number;
  scrollback_bytes: number;
}

/** One entry of `POST /api/attachments`. */
export interface UploadedAttachment {
  id: string;
  url: string;
  mime_type: string;
  filename: string | null;
  size_bytes: number;
  width: number | null;
  height: number | null;
}

export interface Message {
  role: Role;
  content: ContentPart[];
}

export interface Usage {
  input_tokens: number;
  output_tokens: number;
  total_tokens?: number;
  reasoning_tokens?: number;
  cache_read_tokens?: number;
  cache_creation_tokens?: number;
}

export interface ToolDefinition {
  name: string;
  description: string;
  parameters: unknown;
}

// ----- sessions ------------------------------------------------------------------------------

export type ToolDecision =
  | { decision: "approve" }
  | { decision: "deny"; reason: string }
  | { decision: "need_human_approval"; reason: string }
  | { decision: "rejected"; error: string };

export type Phase =
  | { phase: "ready" }
  | { phase: "tools_pending"; calls: ToolCall[] }
  | { phase: "awaiting_approval"; calls: ToolCall[]; decisions: Record<string, ToolDecision> }
  | { phase: "idle" }
  | { phase: "halted"; reason: string };

export type SessionStatus = "idle" | "running" | "needs_approval" | "halted";
export type ApprovalPolicy = "auto_all" | "auto_readonly" | "always_ask";

export const APPROVAL_POLICIES: { value: ApprovalPolicy; label: Key; hint: Key }[] = (["auto_all", "auto_readonly", "always_ask"] as const).map((v) => ({
  value: v,
  label: `policy.${v}` as const,
  hint: `policy.${v}.desc` as const,
}));

/** Plan: read-only tools only, until a plan is approved. Act: everything the policy allows (#201). */
export type SessionMode = "act" | "plan";

export type HandoffStatus = "active" | "handed_off" | "returned";
/** `takeover`: the receiving session works in the source's files; `fork_worktree`: in a copy. */
export type HandoffWorktreeMode = "takeover" | "fork_worktree";

export interface SessionMeta {
  id: string;
  title: string;
  /** `manual` titles are the user's and are never replaced by generated ones. */
  title_source: "default" | "auto" | "manual";
  provider: string;
  model: string;
  approval_policy: ApprovalPolicy;
  /** Session override of the provider's thinking level. */
  reasoning_effort?: ReasoningEffort;
  session_mode?: SessionMode;
  /** Session override of provider-hosted server tools. */
  enabled_server_tools?: ServerToolConfig | null;
  lineage: Lineage;
  status: SessionStatus;
  turn: number;
  message_count: number;
  pinned: boolean;
  archived: boolean;
  is_branch_hidden?: boolean;
  branch_count?: number;
  created_at: number;
  updated_at: number;
}

export interface Lineage {
  parent_session_id: string | null;
  parent_tool_call_id: string | null;
  depth: number;
  workspace_root: string | null;
  /** `workspace_root` lives on this SSH host (#100). */
  workspace_ssh_host_id?: string | null;
  /** `workspace_root` lives on this remote node (#322). */
  remote_node_id?: string | null;
  builtin_groups: string[];
  forked_from?: string | null;
  branch_root_id?: string | null;
  fork_point_seq?: number | null;
  project_id?: string | null;
  kind?: string;
  trigger_mode?: string;
  /** The isolated Git worktree the session works in (#106), while it is active. */
  worktree?: WorktreeBinding | null;
  /** The session that handed this one its task (#200). */
  handoff_from_session_id?: string | null;
  handoff_status?: HandoffStatus | null;
  handoff_worktree_mode?: HandoffWorktreeMode | null;
}

/** A session's Git worktree (#106): root `root_alias` is served from `path`. */
export interface WorktreeBinding {
  id: string;
  root_alias: string;
  source_path: string;
  path: string;
  branch: string;
  base_ref: string;
  base_commit: string;
}

export interface ProjectRoot {
  id: string;
  project_id: string;
  alias: string;
  path: string;
  is_primary: boolean;
  read_only: boolean;
  sort_order: number;
  ssh_host_id?: string | null;
  remote_node_id?: string | null;
  instructions_enabled?: boolean | null;
}

export interface Project {
  id: string;
  name: string;
  description?: string | null;
  default_preset_id?: string | null;
  default_provider_id?: string | null;
  default_model?: string | null;
  instructions?: string | null;
  auto_load_instructions?: boolean;
  instruction_files?: string[];
  load_from_read_only_roots?: boolean;
  /** User-defined display position (ascending, #197). */
  sort_order?: number;
  created_at: string;
  updated_at: string;
  roots: ProjectRoot[];
}

export type InstructionStatus =
  | "frozen"
  | "included"
  | "deduplicated_symlink"
  | "deduplicated_content"
  | "excluded_read_only"
  | "excluded_disabled"
  | "skipped_budget";

export interface DiscoveredInstructionFile {
  root_alias?: string | null;
  is_primary: boolean;
  is_global: boolean;
  file_name: string;
  display_path: string;
  status: InstructionStatus;
  dedup_target?: string | null;
  original_bytes: number;
  included_bytes: number;
  estimated_tokens: number;
  truncated: boolean;
}

export interface DiscoveryReport {
  auto_load_instructions: boolean;
  instruction_files: string[];
  total_bytes: number;
  max_bytes_per_root: number;
  max_total_bytes: number;
  files: DiscoveredInstructionFile[];
}

export interface CreateProjectRootInput {
  alias: string;
  path: string;
  is_primary?: boolean;
  read_only?: boolean;
  sort_order?: number;
  ssh_host_id?: string | null;
  remote_node_id?: string | null;
  instructions_enabled?: boolean | null;
}

export interface CreateProjectInput {
  name: string;
  description?: string | null;
  default_preset_id?: string | null;
  default_provider_id?: string | null;
  default_model?: string | null;
  instructions?: string | null;
  auto_load_instructions?: boolean;
  instruction_files?: string[];
  load_from_read_only_roots?: boolean;
  roots?: CreateProjectRootInput[];
}

export interface PatchProjectInput {
  name?: string;
  description?: string | null;
  default_preset_id?: string | null;
  default_provider_id?: string | null;
  default_model?: string | null;
  instructions?: string | null;
  auto_load_instructions?: boolean;
  instruction_files?: string[];
  load_from_read_only_roots?: boolean;
}

export interface PatchProjectRootInput {
  alias?: string;
  path?: string;
  is_primary?: boolean;
  read_only?: boolean;
  sort_order?: number;
  ssh_host_id?: string | null;
  remote_node_id?: string | null;
  instructions_enabled?: boolean | null;
}

/** The Named Bot a session talks to (#256): its face and name; absent once the bot is deleted. */
export interface SessionBot {
  id: string;
  name: string;
  display_name?: string;
  avatar_kind?: "emoji" | "icon" | "image" | null;
  avatar_ref?: string | null;
  /** It has an animated avatar pack (#328). */
  avatar_pack_version?: string;
  /** How its chats look (#309), where not as the app: an accent theme and a chat scene. */
  accent?: string;
  chat_scene?: string;
  /** It made its `own` scene itself; another number is another page. */
  scene_page?: number;
}

export interface SessionSummary extends SessionMeta {
  active: boolean;
  bot?: SessionBot;
  /** The last loop exited with an error. */
  failed?: boolean;
  /** The latest scheduled or triggered run in the session (#53, #205). */
  automation?: SessionAutomation;
}

/** `GET /sessions?paged=true`. */
export interface SessionPage {
  items: SessionSummary[];
  /** Matches on all pages. */
  total: number;
  has_more: boolean;
  next_cursor?: string;
}

/** `GET /sessions/groups` (#275): the first sessions of every sidebar group and the groups' full sizes. */
export interface SessionGroups {
  /** Keys: a project id (empty outside projects), or `pinned`, `today`, `yesterday`, `last7`, `older`. */
  groups: { key: string; total: number }[];
  items: SessionSummary[];
  archived_total: number;
}

export interface SessionPageQuery {
  q?: string;
  project_id?: string;
  standalone?: boolean;
  archived?: boolean;
  pinned?: boolean;
  updated_since?: number;
  updated_before?: number;
  limit?: number;
  cursor?: string;
}

export interface SessionGroupsQuery {
  by: "project" | "recent";
  archived?: boolean;
  limit?: number;
  /** Where the viewer's today, yesterday and last 7 days start (Unix ms). */
  today: number;
  yesterday: number;
  last7: number;
  /** Comma-separated ids to return wherever they rank. */
  include?: string;
}

/** How a write-back of a trigger's plugin went. */
export interface WriteBack {
  ok: boolean;
  target: string;
  detail?: string | null;
  url?: string | null;
}

export interface SessionAutomation {
  source: "schedule" | "trigger";
  source_id: string;
  source_name: string;
  /** A schedule's local time (`08:30 JST`), or the plugin of a trigger. */
  label: string;
  run_id: string;
  entity_key?: string | null;
  tool_policy: ToolPolicy;
  max_turns: number;
  turns: number;
  cost_usd?: number | null;
  status: "running" | "ok" | "error" | "cancelled";
  error_message?: string | null;
  write_back?: WriteBack | null;
  unread: boolean;
  started_at: string;
  finished_at?: string | null;
}

/** What an unattended run may use. */
export type ToolPolicy = "none" | "read_only" | "approval_rules";

export interface SessionSearchResult extends SessionSummary {
  snippet?: string;
  matched_seq?: number;
  score: number;
}

export interface ForkSessionRequest {
  up_to_seq?: number;
  message?: string;
  attachment_ids?: string[];
  invoked_skills?: InvokedSkill[];
  title?: string;
}

export interface EditMessageRequest {
  content: string;
  attachment_ids?: string[];
  mentioned_files?: string[];
  invoked_skills?: InvokedSkill[];
  provider?: string;
  model?: string;
  cancel_active?: boolean;
}

export interface RegenerateMessageRequest {
  provider?: string;
  model?: string;
  thinking_effort?: ReasoningEffort;
  cancel_active?: boolean;
}

export interface BranchEntry {
  session_id: string;
  model: string;
  provider: string;
  created_at: number;
}

export interface BranchPoint {
  fork_point_seq: number;
  active_index: number;
  branches: BranchEntry[];
}

export interface SessionBranchesResponse {
  branch_root_id: string;
  active_session_id: string;
  total_branches: number;
  branch_points: BranchPoint[];
}

/** Why the loop last stopped with an error; cleared when it runs again. */
export interface LoopError {
  message: string;
  at: number;
  /** Set while an automatic retry is scheduled (Unix ms). */
  retry_at: number | null;
  attempt: number;
  max_attempts: number;
}

/** Provider-neutral thinking level (`default`: leave it to the provider / model). */
export type ReasoningEffort = "default" | "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max";

export interface ProviderDefaults {
  reasoning_effort: ReasoningEffort;
  temperature: number | null;
  max_output_tokens: number | null;
  context_window: number | null;
  timeout_secs: number;
  /** Nucleus sampling, 0–1; absent or null: the provider's default. */
  top_p?: number | null;
  /** Prompt cache lifetime (Anthropic `5m` / `1h`, OpenAI `24h`); absent: the default. */
  prompt_cache_ttl?: PromptCacheTtl | null;
  /** `service_tier` sent with each request (OpenAI); absent: not sent. */
  service_tier?: ServiceTier | null;
}

export type PromptCacheTtl = "5m" | "1h" | "24h";
export type ServiceTier = "auto" | "default" | "flex" | "priority";

export const DEFAULT_PROVIDER_DEFAULTS: ProviderDefaults = {
  reasoning_effort: "default",
  temperature: null,
  max_output_tokens: null,
  context_window: null,
  timeout_secs: 120,
};

export interface AutoRetry {
  enabled: boolean;
  max_attempts: number;
}

export interface SessionSettings {
  provider: string;
  provider_id?: string;
  model: string;
  max_context_tokens: number;
  max_tokens?: number | null;
  builtin_tools: boolean;
  mcp_servers: { id: string; prefix: string }[];
  widgets?: boolean;
  skills?: { id: string; name: string }[];
}

