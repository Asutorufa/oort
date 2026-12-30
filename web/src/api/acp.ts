/** External coding agents over ACP or native `codex app-server` (#118, #176): `Settings → ACP agents`. */

import { request } from "./client";

export type ExternalAgentProtocol = "acp" | "codex_app_server";
export type GoalActionKind = "set" | "pause" | "resume" | "clear";
export type GoalStatus = "active" | "paused" | "completed" | "cancelled" | "other";

export interface GoalCapability {
  version: number;
  control_method?: string | null;
  actions: GoalActionKind[];
}

export interface GoalSnapshot {
  objective: string;
  status: GoalStatus;
  progress?: string | null;
  meta?: unknown;
}

export type GoalAction =
  | { action: "set"; objective: string }
  | { action: "pause" }
  | { action: "resume" }
  | { action: "clear" };

export type AcpTransport =
  | {
      type: "stdio";
      command: string;
      args: string[];
      env: Record<string, string>;
      inherit_env?: boolean;
      env_remove?: string[];
      cwd_override?: string | null;
    }
  | { type: "ssh"; ssh_host_id: string; command: string; args: string[]; env: Record<string, string>; cwd_override?: string | null }
  /** Runs on a remote node (#322), over the node's own connection. */
  | { type: "node"; remote_node_id: string; command: string; args: string[]; env: Record<string, string>; cwd_override?: string | null }
  | { type: "http" | "ws"; url: string; headers: Record<string, string>; tls_insecure_skip_verify?: boolean };

export type AcpTransportType = AcpTransport["type"];
export type PermissionPolicy = "ask" | "auto_allow_readonly" | "delegate";
export type ForwardMcp = "none" | "all" | "selected";

export type ExternalSessionControl = "off" | "read_only" | "control";
export type SessionControlTargetScope = "same_project" | "all";

export interface AcpOptions {
  /** Wire protocol spoken to this external agent (#176). Defaults to `"acp"`. */
  protocol?: ExternalAgentProtocol;
  default_mode?: string | null;
  default_model?: string | null;
  /** Thinking / reasoning effort set on new chats (`thought_level`-category option). */
  default_thought_level?: string | null;
  permission_policy: PermissionPolicy;
  forward_mcp: ForwardMcp;
  forward_mcp_ids: string[];
  expose_oort_internal_mcp: boolean;
  /** Expose Oort session-control tools through the internal MCP bridge (#230). */
  session_control?: ExternalSessionControl;
  /** Target session isolation when `session_control` is enabled (#230). */
  session_control_scope?: SessionControlTargetScope;
  startup_timeout_secs: number;
  idle_ttl_secs: number;
  auto_restart: boolean;
  sandbox_driver?: string | null;
  /** Offer `terminal/*` (#126). */
  delegate_terminal: boolean;
  /** Offer `fs/read_text_file` / `fs/write_text_file` in the workspace (#126). */
  delegate_fs: boolean;
  /** SSH agents: reach the internal MCP bridge through `ssh -R` (#126). */
  ssh_reverse_mcp: boolean;
  ssh_reverse_port?: number | null;
}

/** A sign-in method from `initialize.authMethods`. `type` is absent or `agent` for methods
 * the agent runs itself through `authenticate`. */
export interface AcpAuthMethod {
  id: string;
  name: string;
  description?: string | null;
  type?: "agent" | "terminal";
}

export interface AcpProbe {
  ok: boolean;
  error?: string;
  stderr?: string[];
  agent_info?: { name: string; title?: string; version: string };
  protocol_version: number;
  latency_ms: number;
  capabilities: {
    protocol?: string;
    load_session?: boolean;
    image?: boolean;
    audio?: boolean;
    embedded_context?: boolean;
    mcp_http?: boolean;
    mcp_sse?: boolean;
    list?: boolean;
    fork?: boolean;
    resume?: boolean;
    close?: boolean;
    logout?: boolean;
    steering?: boolean;
    goal?: boolean | GoalCapability;
    plan_delta?: boolean;
    subagents?: boolean;
    client_terminal?: boolean;
    client_fs?: boolean;
  };
  modes: { id: string; name: string }[];
  current_mode?: string;
  config_options?: AcpConfigOption[];
  auth_methods: AcpAuthMethod[];
  /** `session/new` answered `-32000`: the agent wants `authenticate` first. */
  auth_required?: boolean;
  transport: AcpTransportType;
  tested_at: string;
}

export interface AcpAgent {
  id: string;
  name: string;
  enabled: boolean;
  transport: AcpTransport;
  options: AcpOptions;
  probe?: AcpProbe | null;
  created_at: string;
  updated_at: string;
}

export interface AcpAgentInput {
  name: string;
  enabled: boolean;
  transport: AcpTransport;
  options: AcpOptions;
}

export interface AcpPreset {
  id: string;
  name: string;
  description: string;
  docs: string;
  agent: { name: string; transport: AcpTransport; options?: Partial<AcpOptions> };
}

/** A session config option the agent advertises (`configOptions`): model, thought level, … */
export type AcpConfigOption = {
  id: string;
  name: string;
  description?: string | null;
  /** `mode`, `model`, `model_config`, `thought_level`, or the agent's own (`_…`). */
  category?: string | null;
} & (
  | { type: "select"; current_value: string; options: { value: string; name: string; description?: string | null; group?: string | null }[] }
  | { type: "boolean"; current_value: boolean }
);

/** One quota window of the agent's account (e.g. 5 hours, 7 days). */
export interface AcpRateLimitWindow {
  used_percent: number;
  window_minutes?: number | null;
  /** Unix seconds. */
  resets_at?: number | null;
}

/** The agent account's quota, when the backend reports one (Codex app-server). */
export interface AcpRateLimits {
  primary?: AcpRateLimitWindow | null;
  secondary?: AcpRateLimitWindow | null;
  credits?: { has_credits?: boolean | null; unlimited?: boolean | null; balance?: string | null } | null;
  plan_type?: string | null;
  limit_name?: string | null;
  /** Why usage is blocked, e.g. `rate_limit_reached`. */
  reached?: string | null;
}

/** What `SessionDetail.acp` holds for a session driven by an external agent. */
export interface AcpSessionView {
  agent_id: string | null;
  agent_name: string | null;
  transport: AcpTransportType | null;
  protocol?: ExternalAgentProtocol | null;
  acp_session_id: string | null;
  mode: string | null;
  modes: { id: string; name: string; description?: string | null }[];
  config_options?: AcpConfigOption[];
  commands: { name: string; description: string; input?: { hint?: string } | null }[];
  capabilities: Record<string, unknown> | null;
  connected: boolean;
  /** The agent's last `usage_update`: context tokens used, window size and cost so far. */
  usage?: { used: number; size: number; cost?: { amount: number; currency: string } | null } | null;
  /** Active or terminal session goal snapshot, when advertised by the backend (#176). */
  goal?: GoalSnapshot | null;
  /** Goal control actions advertised by the backend (#176). */
  goal_capability?: GoalCapability | null;
  /** The agent account's latest quota, kept in memory while the agent runs. */
  rate_limits?: AcpRateLimits | null;
}

/** A permission option the agent offered (`session/request_permission`). */
export interface AcpPermissionOption {
  optionId: string;
  name: string;
  kind: "allow_once" | "allow_always" | "reject_once" | "reject_always";
}

export const DEFAULT_OPTIONS: AcpOptions = {
  protocol: "acp",
  default_mode: null,
  default_model: null,
  default_thought_level: null,
  permission_policy: "ask",
  forward_mcp: "selected",
  forward_mcp_ids: [],
  expose_oort_internal_mcp: false,
  session_control: "off",
  session_control_scope: "same_project",
  startup_timeout_secs: 30,
  idle_ttl_secs: 900,
  auto_restart: true,
  sandbox_driver: null,
  delegate_terminal: true,
  delegate_fs: true,
  ssh_reverse_mcp: false,
  ssh_reverse_port: null,
};

/** Fallback quick-add preset for `codex app-server` if not already included by the server. */
export const CODEX_APP_SERVER_PRESET: AcpPreset = {
  id: "codex-app-server",
  name: "Codex App Server (codex app-server)",
  description: "Direct Rust codex app-server JSON-RPC over stdio (native goals, thread/fork, planDelta; no Node.js).",
  docs: "https://github.com/openai/codex",
  agent: {
    name: "Codex App Server",
    transport: {
      type: "stdio",
      command: "codex",
      args: ["app-server", "--listen", "stdio://"],
      env: {},
      inherit_env: true,
    },
    options: {
      protocol: "codex_app_server",
    },
  },
};

/** One of the agent's own sessions (`session/list`). */
export interface AcpListedSession {
  session_id: string;
  cwd: string;
  title?: string;
  updated_at?: string;
  /** The Oort chat already bound to it. */
  oort_session_id?: string;
}

export interface AcpListedSessions {
  agent_id: string;
  agent_name: string;
  sessions: AcpListedSession[];
  can_fork: boolean;
  can_load: boolean;
}

export interface AcpAuthResult {
  ok: boolean;
  error?: string;
  probe?: AcpProbe;
}

/** Dispatched on `window` whenever agents are created, updated or deleted. */
export const ACP_AGENTS_CHANGED = "oort:acp-agents-changed";
const changed = () => window.dispatchEvent(new Event(ACP_AGENTS_CHANGED));

const at = (id: string) => `/acp/agents/${encodeURIComponent(id)}`;

export const acp = {
  list: () => request<AcpAgent[]>("GET", "/acp/agents"),
  get: (id: string) => request<AcpAgent>("GET", at(id)),
  create: async (input: AcpAgentInput) => {
    const a = await request<AcpAgent>("POST", "/acp/agents", input);
    changed();
    return a;
  },
  update: async (id: string, input: AcpAgentInput) => {
    const a = await request<AcpAgent>("PATCH", at(id), input);
    changed();
    return a;
  },
  remove: async (id: string) => {
    await request<void>("DELETE", at(id));
    changed();
  },
  test: async (id: string) => {
    const r = await request<AcpProbe>("POST", `${at(id)}/test`);
    changed();
    return r;
  },
  /** Probes unsaved settings; `id` lets masked secrets of a saved agent be reused. */
  testDraft: (input: AcpAgentInput, id?: string) => request<AcpProbe>("POST", "/acp/agents/test", { ...input, id }),
  import: async (map: Record<string, unknown>) => {
    const r = await request<{ created: string[]; updated: string[] }>("POST", "/acp/agents/import", map);
    changed();
    return r;
  },
  presets: () => request<AcpPreset[]>("GET", "/acp/presets"),
  authenticate: async (id: string, methodId: string) => {
    const r = await request<AcpAuthResult>("POST", `${at(id)}/authenticate`, { method_id: methodId });
    changed();
    return r;
  },
  logout: (id: string) => request<AcpAuthResult>("POST", `${at(id)}/logout`),
  /** The agent's own sessions (`session/list`), optionally only those in `cwd`. */
  listSessions: (id: string, cwd?: string) =>
    request<AcpListedSessions>("GET", `${at(id)}/sessions${cwd ? `?cwd=${encodeURIComponent(cwd)}` : ""}`),
  /** Adopts one of them as an Oort chat; `fork` runs `session/fork` first. */
  importSession: (id: string, body: { acp_session_id: string; cwd?: string; title?: string; fork?: boolean }) =>
    request<{ id: string }>("POST", `${at(id)}/sessions/import`, body),
};

/** Whether a chat's agent supports `session/list` / `session/fork`: the live capabilities
 * (`sessionCapabilities`) or, offline, the last probe's flags. */
export function acpCan(view: AcpSessionView | null | undefined, what: "list" | "fork"): boolean {
  const c = view?.capabilities as Record<string, unknown> | null | undefined;
  if (!c) return false;
  const sc = c.sessionCapabilities as Record<string, unknown> | undefined;
  if (sc) return sc[what] != null;
  return c[what] === true;
}

/** Whether a chat error is the agent asking for `authenticate`. */
export const isAuthRequired = (message: string | null | undefined) => !!message && message.includes("auth_required");

/** `stdio · claude-agent-acp`, as shown under an agent's name. */
export function transportLabel(t: AcpTransport): string {
  switch (t.type) {
    case "stdio": {
      const pkg = t.args.find((a) => !a.startsWith("-"));
      const cmd = t.command === "npx" && pkg ? (pkg.split("/").pop() ?? pkg) : [t.command, ...t.args].join(" ");
      return `stdio · ${cmd || "—"}`;
    }
    case "ssh":
    case "node":
      return `${t.type} · ${t.command || "—"}`;
    default:
      return `${t.type} · ${t.url.replace(/^\w+:\/\//, "")}`;
  }
}

export { capabilityBadges } from "../lib/sessionGoal";
