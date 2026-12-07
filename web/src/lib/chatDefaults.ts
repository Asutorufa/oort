/**
 * The new-chat composer's last-used settings (#150), kept in one versioned `localStorage` entry
 * shared by the welcome screen and the command palette.
 *
 * Saved ids may outlive what they point at (a deleted MCP server, a disabled provider): they are
 * reconciled against the live lists with {@link reconcileChatDefaults} once those have loaded.
 */
import type { ReasoningEffort, Visuals } from "../api/types";

export type WorkspaceMode = "project" | "single" | "none";

export interface ChatDefaults {
  /** Native model; ignored while an ACP agent is selected. */
  providerId: string;
  model: string;
  /** Thinking level for native models (`default` follows the provider). */
  reasoningEffort: ReasoningEffort;
  /** An external ACP agent (#118) runs the chat instead of a native model. */
  acpAgentId: string | null;
  /** Last-used ACP config options (model, thought_level, etc.) per agent id. */
  acpConfig: Record<string, Record<string, string | boolean>>;
  presetId: string | null;
  groups: string[];
  serverIds: string[];
  skillIds: string[];
  visuals: Visuals;
  wsMode: WorkspaceMode;
  projectId: string | null;
  /** SSH host id of the single folder; "" for this machine. */
  workspaceHost: string;
  /** Last single folder per host ("" = this machine), so switching hosts restores each one. */
  workspaces: Record<string, string>;
  /** Git worktree isolation (#106). */
  isolateWorktree: boolean;
}

export const CHAT_DEFAULTS_KEY = "oort.chatDefaults.v1";

export const DEFAULT_GROUPS = ["core_ux", "memory", "utilities"];

export function emptyChatDefaults(): ChatDefaults {
  return {
    providerId: "",
    model: "",
    reasoningEffort: "default",
    acpAgentId: null,
    acpConfig: {},
    presetId: null,
    groups: [...DEFAULT_GROUPS],
    serverIds: [],
    skillIds: [],
    visuals: "auto",
    wsMode: "none",
    projectId: null,
    workspaceHost: "",
    workspaces: {},
    isolateWorktree: false,
  };
}

/** The current single folder of `d`. */
export function currentWorkspace(d: ChatDefaults): string {
  return d.workspaces[d.workspaceHost] ?? "";
}

type Store = Pick<Storage, "getItem" | "setItem" | "removeItem">;

const browserStore = (): Store | null => (typeof localStorage === "undefined" ? null : localStorage);

const str = (v: unknown, fallback: string) => (typeof v === "string" ? v : fallback);
const optStr = (v: unknown) => (typeof v === "string" && v ? v : null);
const strList = (v: unknown, fallback: string[]) =>
  Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : fallback;

/** Field-by-field: one bad value never discards the rest. */
export function parseChatDefaults(raw: string | null): ChatDefaults {
  const d = emptyChatDefaults();
  if (!raw) return d;
  let v: Record<string, unknown>;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return d;
    v = parsed as Record<string, unknown>;
  } catch {
    return d;
  }
  const workspaces: Record<string, string> = {};
  if (v.workspaces && typeof v.workspaces === "object" && !Array.isArray(v.workspaces)) {
    for (const [host, path] of Object.entries(v.workspaces)) if (typeof path === "string") workspaces[host] = path;
  }
  const acpConfig: Record<string, Record<string, string | boolean>> = {};
  if (v.acpConfig && typeof v.acpConfig === "object" && !Array.isArray(v.acpConfig)) {
    for (const [agentId, cfg] of Object.entries(v.acpConfig)) {
      if (!cfg || typeof cfg !== "object" || Array.isArray(cfg)) continue;
      const entries: Record<string, string | boolean> = {};
      for (const [k, val] of Object.entries(cfg as Record<string, unknown>)) {
        if (typeof val === "string" || typeof val === "boolean") entries[k] = val;
      }
      if (Object.keys(entries).length > 0) acpConfig[agentId] = entries;
    }
  }
  const reasoningEffort: ReasoningEffort =
    v.reasoningEffort === "default" ||
    v.reasoningEffort === "off" ||
    v.reasoningEffort === "low" ||
    v.reasoningEffort === "medium" ||
    v.reasoningEffort === "high"
      ? v.reasoningEffort
      : d.reasoningEffort;
  return {
    providerId: str(v.providerId, d.providerId),
    model: str(v.model, d.model),
    reasoningEffort,
    acpAgentId: optStr(v.acpAgentId),
    acpConfig,
    presetId: optStr(v.presetId),
    groups: strList(v.groups, d.groups),
    serverIds: strList(v.serverIds, d.serverIds),
    skillIds: strList(v.skillIds, d.skillIds),
    visuals: v.visuals === "auto" || v.visuals === "minimal" || v.visuals === "off" ? v.visuals : d.visuals,
    wsMode: v.wsMode === "project" || v.wsMode === "single" || v.wsMode === "none" ? v.wsMode : d.wsMode,
    projectId: optStr(v.projectId),
    workspaceHost: str(v.workspaceHost, d.workspaceHost),
    workspaces,
    isolateWorktree: v.isolateWorktree === true,
  };
}

/** Keys the welcome screen and command palette used before the unified entry. */
const LEGACY_KEYS = [
  "oort.projectId",
  "oort.groups",
  "oort.workspace",
  "oort.workspaceHost",
  "oort.visuals",
  "oort.acpAgentId",
  "oort.isolateWorktree",
];

/** Carries the old scattered keys over once, then removes them. */
function migrateLegacy(store: Store): ChatDefaults | null {
  const get = (k: string) => store.getItem(k);
  if (LEGACY_KEYS.every((k) => get(k) === null)) return null;
  const d = emptyChatDefaults();
  try {
    d.groups = strList(JSON.parse(get("oort.groups") ?? "null"), d.groups);
  } catch {
    /* keep the default groups */
  }
  d.projectId = optStr(get("oort.projectId"));
  d.wsMode = d.projectId ? "project" : "none";
  d.workspaceHost = get("oort.workspaceHost") ?? "";
  const ws = get("oort.workspace");
  if (ws) d.workspaces[d.workspaceHost] = ws;
  const vis = get("oort.visuals");
  if (vis === "auto" || vis === "minimal" || vis === "off") d.visuals = vis;
  d.acpAgentId = optStr(get("oort.acpAgentId"));
  d.isolateWorktree = get("oort.isolateWorktree") === "1";
  for (const k of LEGACY_KEYS) store.removeItem(k);
  return d;
}

export function loadChatDefaults(store: Store | null = browserStore()): ChatDefaults {
  if (!store) return emptyChatDefaults();
  const raw = store.getItem(CHAT_DEFAULTS_KEY);
  if (raw === null) {
    const migrated = migrateLegacy(store);
    if (migrated) {
      saveChatDefaults(migrated, store);
      return migrated;
    }
  }
  return parseChatDefaults(raw);
}

export function saveChatDefaults(d: ChatDefaults, store: Store | null = browserStore()): void {
  try {
    store?.setItem(CHAT_DEFAULTS_KEY, JSON.stringify(d));
  } catch {
    /* storage full or disabled: the settings just aren't remembered */
  }
}

/** Merges `patch` into what is saved (for entry points that change only part of it). */
export function updateChatDefaults(patch: Partial<ChatDefaults>, store: Store | null = browserStore()): ChatDefaults {
  const next = { ...loadChatDefaults(store), ...patch };
  saveChatDefaults(next, store);
  return next;
}

/** The live server state; a list that has not loaded yet (`null` / `undefined`) leaves its ids alone. */
export interface LiveChatState {
  providers?: { id: string; is_enabled: boolean }[] | null;
  servers?: { id: string; is_enabled: boolean }[] | null;
  skills?: { id: string }[] | null;
  projects?: { id: string }[] | null;
  presets?: { id: string }[] | null;
  agents?: { id: string; enabled: boolean }[] | null;
}

/**
 * Drops what no longer exists (or is disabled) and falls back to the app's normal defaults:
 * the first enabled provider with its default model, no ACP agent, no preset, no workspace.
 * Returns `d` itself when nothing changed, so it can be used directly as a state update.
 */
export function reconcileChatDefaults(d: ChatDefaults, live: LiveChatState): ChatDefaults {
  const next = { ...d };
  let changed = false;
  const set = <K extends keyof ChatDefaults>(k: K, v: ChatDefaults[K]) => {
    next[k] = v;
    changed = true;
  };
  const ids = (list: { id: string }[]) => new Set(list.map((x) => x.id));

  if (live.providers && d.providerId && !live.providers.some((p) => p.id === d.providerId && p.is_enabled)) {
    set("providerId", "");
    // The saved model belonged to the missing provider.
    set("model", "");
  }
  if (live.agents && d.acpAgentId && !live.agents.some((a) => a.id === d.acpAgentId && a.enabled)) {
    set("acpAgentId", null);
  }
  if (live.presets && d.presetId && !ids(live.presets).has(d.presetId)) set("presetId", null);
  if (live.projects && d.projectId && !ids(live.projects).has(d.projectId)) {
    set("projectId", null);
    if (d.wsMode === "project") set("wsMode", "none");
  }
  if (live.servers) {
    const ok = new Set(live.servers.filter((s) => s.is_enabled).map((s) => s.id));
    const kept = d.serverIds.filter((id) => ok.has(id));
    if (kept.length !== d.serverIds.length) set("serverIds", kept);
  }
  if (live.skills) {
    const ok = ids(live.skills);
    const kept = d.skillIds.filter((id) => ok.has(id));
    if (kept.length !== d.skillIds.length) set("skillIds", kept);
  }
  return changed ? next : d;
}
