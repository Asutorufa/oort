import type {
  ApprovalPolicy,
  AutoRetry,
  ProviderDefaults,
  ReasoningEffort,
  ServerToolConfig,
  SessionMode,
  Vendor,
} from "./core";

export type ProviderKind = "openai" | "anthropic" | "gemini" | "openai_compatible" | "mock";
export type SecretSource = "none" | "inline" | "env";

export const PROVIDER_KINDS: { value: ProviderKind; label: string }[] = [
  { value: "openai", label: "OpenAI (Responses API)" },
  { value: "anthropic", label: "Anthropic" },
  { value: "gemini", label: "Gemini" },
  { value: "openai_compatible", label: "OpenAI-compatible (Chat Completions)" },
  { value: "mock", label: "Mock (offline)" },
];

export interface Provider {
  id: string;
  name: string;
  kind: ProviderKind;
  vendor: Vendor;
  base_url: string | null;
  /** Masked (`AIza…9x2Q`) or an `env:NAME` reference. */
  api_key: string | null;
  api_key_source: SecretSource;
  default_model: string;
  extra_headers: Record<string, string>;
  default_server_tools: ServerToolConfig;
  extra_body: Record<string, unknown> | null;
  is_enabled: boolean;
  auto_retry: AutoRetry;
  defaults: ProviderDefaults;
  created_at: number;
  updated_at: number;
}

export interface ProviderInput {
  name?: string;
  kind?: ProviderKind;
  vendor?: Vendor;
  base_url?: string;
  /** Empty or the masked value keeps the stored key. */
  api_key?: string;
  default_model?: string;
  extra_headers?: Record<string, string>;
  default_server_tools?: ServerToolConfig;
  extra_body?: Record<string, unknown> | null;
  is_enabled?: boolean;
  auto_retry?: AutoRetry;
  defaults?: ProviderDefaults;
  ping?: boolean;
}

export interface ProviderTest {
  ok: boolean;
  latency_ms: number;
  model_checked: string | null;
  model_found: boolean | null;
  models: string[];
  error: string | null;
}

// ----- MCP -----------------------------------------------------------------------------------

export type McpTransport = "streamable_http" | "stdio";

export type McpAuth =
  | { type: "none" }
  | { type: "bearer"; token: string; token_source?: SecretSource }
  | ({ type: "oauth" } & Record<string, unknown>);

export interface McpServer {
  id: string;
  name: string;
  transport: McpTransport;
  url: string | null;
  command: string | null;
  args: string[];
  env: Record<string, string>;
  headers: Record<string, string>;
  auth: McpAuth;
  is_enabled: boolean;
  created_at: number;
  updated_at: number;
  oauth?: OAuthStatus;
}

export interface OAuthStatus {
  status: "connected" | "auth_required";
  issuer: string;
  scopes: string;
  expires_at: number | null;
  client_source: "dcr" | "manual";
  client_id: string;
  has_refresh_token: boolean;
}

export interface McpServerInput {
  name?: string;
  transport?: McpTransport;
  url?: string;
  command?: string;
  args?: string[];
  env?: Record<string, string>;
  headers?: Record<string, string>;
  auth?: { type: "none" } | { type: "bearer"; token?: string } | { type: "oauth"; client_id?: string; client_secret?: string; scopes?: string };
  is_enabled?: boolean;
}

export interface McpToolInfo {
  name: string;
  title: string | null;
  description: string | null;
  read_only: boolean;
  input_schema: unknown;
}

export interface McpPromptArgInfo {
  name: string;
  description: string | null;
  required: boolean;
}

export interface McpPromptInfo {
  name: string;
  title: string | null;
  description: string | null;
  arguments: McpPromptArgInfo[];
}

export interface McpResourceInfo {
  uri: string;
  name: string;
  title: string | null;
  description: string | null;
  mime_type: string | null;
  size: number | null;
}

export interface McpResourceTemplateInfo {
  uri_template: string;
  name: string;
  title: string | null;
  description: string | null;
  mime_type: string | null;
}

export interface McpTest {
  ok: boolean;
  latency_ms: number;
  server_info: { name: string; version: string; protocol_version: string; instructions: string | null } | null;
  tools: McpToolInfo[];
  prompts?: McpPromptInfo[];
  resources?: McpResourceInfo[];
  resource_templates?: McpResourceTemplateInfo[];
  error: string | null;
}

export interface ToolCallResult {
  ok: boolean;
  latency_ms: number;
  is_error: boolean;
  content: unknown;
  structured_content: unknown;
  text: string | null;
  error: string | null;
}

// ----- presets -------------------------------------------------------------------------------

export interface Preset {
  visuals?: Visuals;
  id: string;
  name: string;
  description: string;
  provider_id: string;
  model: string;
  system_prompt: string;
  mcp_server_ids: string[];
  builtin_tools: boolean;
  approval_policy: ApprovalPolicy;
  /** The mode new sessions start in (#201). */
  session_mode?: SessionMode;
  skill_ids: string[];
  builtin_groups: string[];
  workspace_root: string | null;
  /** Every folder new sessions mount, one of them primary (`workspace_root` follows it). */
  workspace_roots?: WorkspaceRootSpec[];
  reasoning_effort: ReasoningEffort;
  /** Sticker packs the AI may use (#45); `null`: every pack switched on for the AI. */
  sticker_packs?: string[] | null;
  /** Named Bot fields (#256). */
  is_bot?: boolean;
  display_name?: string | null;
  avatar_kind?: AvatarKind | null;
  avatar_ref?: string | null;
  /** The revision of the animated avatar pack it shows (#328); set by `/bots/:id/avatar`. */
  avatar_pack_version?: string | null;
  bio?: string;
  memory_scope?: MemoryScope;
  /** MCP servers the bot's sessions may ever use; `null`: no cap. */
  allowed_mcp_servers?: string[] | null;
  /** Builtin tool groups the bot's sessions may ever have; `null`: no cap. */
  allowed_tools?: string[] | null;
  sort_order?: number;
  /** The accent theme and the chat scene of its chats (#309); `null`: those of the app. */
  accent?: string | null;
  chat_scene?: string | null;
  /** The page of its `own` scene, when it made one; `null`: the one every bot has. */
  scene_html?: string | null;
  /** A change an external agent proposed with `save_bot`, waiting for review (#256). */
  pending_review?: BotProposal | null;
  created_at: number;
  updated_at: number;
}

export type AvatarKind = "emoji" | "icon" | "image";
/** One workspace folder of a preset / bot. */
export interface WorkspaceRootSpec {
  path: string;
  /** Short name tools use (`<alias>/<path>`); from the folder name when absent. */
  alias?: string;
  is_primary: boolean;
  read_only: boolean;
}
/** A staged `save_bot` proposal: the bot's editable fields as the agent wants them. */
export interface BotProposal {
  display_name?: string;
  bio?: string;
  avatar_kind?: AvatarKind | null;
  avatar_ref?: string | null;
  system_prompt?: string;
  sticker_pack_ids?: string[] | null;
  memory_scope?: MemoryScope;
  allowed_tools?: string[] | null;
  /** MCP server names (ids when the server is gone). */
  allowed_mcp_servers?: string[] | null;
  accent?: string | null;
  chat_scene?: string | null;
  /** The page of its `own` scene, when it made one; `null`: the one every bot has. */
  scene_html?: string | null;
}
/** The persona fields of a preset, edited in the Bot editor (absent from an update: kept). */
export type BotField = "is_bot" | "display_name" | "avatar_kind" | "avatar_ref" | "bio" | "memory_scope" | "allowed_mcp_servers" | "allowed_tools" | "sort_order" | "accent" | "chat_scene" | "scene_html" | "pending_review";
/** Which memories a bot reads and writes: shared, only its own, or shared + its own. */
export type MemoryScope = "global" | "bot_only" | "custom";

export type PresetInput = Partial<Omit<Preset, "id" | "created_at" | "updated_at" | "avatar_pack_version">>;

// ----- skills --------------------------------------------------------------------------------

export interface Skill {
  id: string;
  name: string;
  description: string;
  body: string;
  allowed_tools: string[];
  tags: string[];
  source:
    | { kind: "file"; path: string }
    | { kind: "db" }
    | { kind: "plugin"; plugin: string; path: string }
    | { kind: "mcp"; server_id: string; server: string; uri: string; fingerprint: string };
  /** App skills only: how often the content was saved. */
  version?: number;
  updated_at: number;
  editable: boolean;
  user_invocable: boolean;
  argument_hint: string | null;
  execution_mode: "inline" | "subagent";
  subagent_profile: string | null;
}

export interface SkillInput {
  name?: string;
  description?: string;
  body?: string;
  allowed_tools?: string[];
  tags?: string[];
  user_invocable?: boolean;
  argument_hint?: string;
  execution_mode?: "inline" | "subagent";
  subagent_profile?: string;
}

/** One version of an app skill (#265). */
export interface SkillVersion {
  version: number;
  current: boolean;
  name: string;
  author: "user" | "agent";
  /** The chat it was written in, if that still exists. */
  session_id: string | null;
  saved_at: number;
  /** Against the version before it; null for the oldest one. */
  diff: string | null;
  /** What restoring it would change now; null for the current one. */
  restore_diff: string | null;
}

export interface SkillSettings {
  suggest_updates: boolean;
}

export interface SkillsReload {
  file_skills: number;
  warnings: string[];
  dirs: string[];
}

// ----- widgets -------------------------------------------------------------------------------

export type WidgetType =
  | "metrics_chart"
  | "data_table"
  | "interactive_form"
  | "approval_diff"
  | "action_chips"
  | "columns"
  | "tabs"
  | "accordion"
  | "interactive_diagram"
  | "quiz"
  | "stepper"
  | "inline_html"
  | "inline_svg"
  | "media_cards";

/** How readily a chat answers with widgets (`off` removes `render_widget`). */
export type Visuals = "auto" | "minimal" | "off";
export const VISUALS: Visuals[] = ["auto", "minimal", "off"];

/** Arguments of a `render_widget` call. */
export interface WidgetSpec {
  widget_type: WidgetType | string;
  /** Optional stable slug: reusing the same id replaces an earlier card in place. */
  id?: string;
  title?: string;
  data: Record<string, unknown>;
}

// ----- plan, commands, memories ------------------------------------------------------------

export type PlanStatus = "pending" | "in_progress" | "done" | "skipped";

export interface PlanStep {
  id: string;
  title: string;
  status: PlanStatus;
}

export interface CommandInfo {
  name: string;
  kind: "command" | "skill" | "mcp_prompt";
  /** An ACP agent's own command (sent to the agent as text), listed apart from Oort's. */
  agent?: boolean;
  description: string;
  argument_hint: string | null;
  subagent: boolean;
  needs_session: boolean;
  server?: string | null;
  prompt_name?: string | null;
  arguments?: McpPromptArgInfo[];
}

export interface CommandResult {
  message: string;
  effect: { navigate_session?: string; download?: string; insert_text?: string; export_dialog?: boolean };
}

// ----- export & backup (#72) -----------------------------------------------------------------

export interface ExportOptions {
  format?: "md" | "json";
  includeThinking?: boolean;
  includeTools?: boolean;
  /** Only these turns, by the `seq` they start with; absent or `null`: all of them. */
  turns?: number[] | null;
  /** Replaces file paths and what looks like a key. */
  redact?: boolean;
}

export type ConflictStrategy = "skip" | "overwrite" | "rename";
export type ImportKind = "provider" | "mcp_server" | "skill" | "preset" | "memory" | "pricing" | "budget";
export type ImportAction = "create" | "update" | "skip";

export interface ConfigImportItem {
  kind: ImportKind;
  name: string;
  action: ImportAction;
  note?: string;
}

export interface ConfigImportReport {
  dry_run: boolean;
  strategy: ConflictStrategy;
  counts: { created: number; updated: number; skipped: number };
  items: ConfigImportItem[];
}

/** What a memory is about (#257). */
export type MemoryCategory = "preferences" | "routines" | "people" | "places" | "work" | "general";
/** Which bots may read a memory: every session, one bot's private notebook, or chosen bots. */
export type MemoryScopeType = "global" | "bot_only" | "selected_bots";

export interface Memory {
  id: string;
  title: string;
  content: string;
  tags: string[];
  scope: string;
  category: MemoryCategory;
  scope_type: MemoryScopeType;
  allowed_bot_ids: string[];
  /** A switched-off memory stays in the notebook but no assistant sees it. */
  enabled: boolean;
  /** The conversation that created or last updated it. */
  source_session_id?: string | null;
  /** The tool call (in that conversation) that saved it. */
  source_message_id?: string | null;
  /** `user`: edited by the person, locked against agent overwrites. */
  updated_by: "user" | "agent";
  created_at: number;
  updated_at: number;
  score?: number;
}

/** Builtin tool groups; labels and hints are `groups.<id>` / `groups.<id>.hint` in the dictionaries. */
export const BUILTIN_GROUPS: { id: "self_config" | "core_ux" | "memory" | "utilities" | "subagent" | "workspace" | "session_control" }[] = [
  { id: "self_config" },
  { id: "core_ux" },
  { id: "memory" },
  { id: "utilities" },
  { id: "subagent" },
  { id: "workspace" },
  { id: "session_control" },
];

/** The cached full text of a truncated tool result. */
export interface ToolOutputView {
  id: string;
  tool_name: string;
  content: string;
  total_chars: number;
  total_lines: number;
}

export interface WorkspaceFileContent {
  path: string;
  content: string;
  size: number;
}

export interface WorkspaceFileWriteResponse {
  path: string;
  bytes: number;
}

/** A sticker's searchable metadata (#45), as an approval card shows it. */
export interface StickerMeta {
  label: string;
  emoji: string;
  text: string;
  mood: string[];
  when: string;
}

/** A skill an MCP server offers (the skills extension). */
export interface McpSkillView {
  server_id: string;
  server: string;
  uri: string;
  name: string;
  description: string;
  /** What an approval binds to; absent for a dynamic skill. */
  fingerprint?: string;
  status: "approved" | "pending" | "changed" | "dynamic" | "invalid";
  skill_name?: string;
  error?: string;
}

export interface McpSkillList {
  skills: McpSkillView[];
  errors?: string[];
}

export interface McpSkillPreview {
  uri: string;
  text: string;
  fingerprint: string;
}
