/** External coding agents over the Agent Client Protocol (#118): `Settings → ACP agents`. */

import { request } from "./client";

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
  | { type: "http" | "ws"; url: string; headers: Record<string, string>; tls_insecure_skip_verify?: boolean };

export type AcpTransportType = AcpTransport["type"];
export type PermissionPolicy = "ask" | "auto_allow_readonly" | "delegate";
export type ForwardMcp = "none" | "all" | "selected";

export interface AcpOptions {
  default_mode?: string | null;
  default_model?: string | null;
  permission_policy: PermissionPolicy;
  forward_mcp: ForwardMcp;
  forward_mcp_ids: string[];
  expose_oort_internal_mcp: boolean;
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

/** What `SessionDetail.acp` holds for a session driven by an ACP agent. */
export interface AcpSessionView {
  agent_id: string | null;
  agent_name: string | null;
  transport: AcpTransportType | null;
  acp_session_id: string | null;
  mode: string | null;
  modes: { id: string; name: string; description?: string | null }[];
  config_options?: AcpConfigOption[];
  commands: { name: string; description: string; input?: { hint?: string } | null }[];
  capabilities: Record<string, unknown> | null;
  connected: boolean;
  /** The agent's last `usage_update`: context tokens used, window size and cost so far. */
  usage?: { used: number; size: number; cost?: { amount: number; currency: string } | null } | null;
}

/** A permission option the agent offered (`session/request_permission`). */
export interface AcpPermissionOption {
  optionId: string;
  name: string;
  kind: "allow_once" | "allow_always" | "reject_once" | "reject_always";
}

export const DEFAULT_OPTIONS: AcpOptions = {
  default_mode: null,
  default_model: null,
  permission_policy: "ask",
  forward_mcp: "selected",
  forward_mcp_ids: [],
  expose_oort_internal_mcp: false,
  startup_timeout_secs: 30,
  idle_ttl_secs: 900,
  auto_restart: true,
  sandbox_driver: null,
  delegate_terminal: true,
  delegate_fs: true,
  ssh_reverse_mcp: false,
  ssh_reverse_port: null,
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
      return `ssh · ${t.command || "—"}`;
    default:
      return `${t.type} · ${t.url.replace(/^\w+:\/\//, "")}`;
  }
}

/** Capability badges from the last `Test`. */
export function capabilityBadges(p: AcpProbe | null | undefined): string[] {
  if (!p?.ok) return [];
  const out: string[] = [];
  if (p.capabilities.load_session) out.push("loadSession");
  if (p.modes.length) out.push(`modes (${p.modes.length})`);
  if (p.capabilities.mcp_http || p.capabilities.mcp_sse) out.push("mcpServers");
  if (p.capabilities.image) out.push("image");
  if (p.capabilities.audio) out.push("audio");
  if (p.capabilities.embedded_context) out.push("embeddedContext");
  if (p.capabilities.list) out.push("session/list");
  if (p.capabilities.fork) out.push("session/fork");
  return out;
}
