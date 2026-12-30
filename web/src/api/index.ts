import type { ResolvePlanRequest } from "../lib/plan";
import { ApiError, request } from "./client";
import type {
  ReasoningEffort,
  CreateSessionRequest,
  InputRequest,
  McpServer,
  McpServerInput,
  McpTest,
  MessagePage,
  Preset,
  PresetInput,
  Provider,
  ProviderInput,
  ProviderTest,
  ServerToolConfig,
  SessionDetail,
  SessionMentionCandidate,
  SessionMode,
  EditMessageRequest,
  ForkSessionRequest,
  RegenerateMessageRequest,
  SessionBranchesResponse,
  SessionGroups,
  SessionGroupsQuery,
  SessionPage,
  SessionPageQuery,
  SessionSearchResult,
  SessionSummary,
  ApprovalPolicy,
  Skill,
  SkillInput,
  SkillSettings,
  SkillVersion,
  SkillsReload,
  McpSkillList,
  McpSkillPreview,
  McpSkillView,
  OAuthStatus,
  ToolCallResult,
  CommandInfo,
  CommandResult,
  Memory,
  MemoryCategory,
  UploadedAttachment,
  ToolOutputView,
  WorkspaceFileEntry,
  ContextProvider,
  ResolvedContext,
  BgTaskSummary,
  BgTaskRead,
  CanvasContentResponse,
  TerminalConfig,
  TerminalInfo,
  WorkspaceFileContent,
  WorkspaceFileWriteResponse,
  ExportOptions,
  ConfigImportReport,
  ConflictStrategy,
} from "./types";

export { ApiError, errorText } from "./client";
export { projects, PROJECTS_CHANGED } from "./projects";
export { ssh, SSH_HOSTS_CHANGED } from "./ssh";
import type { GoalAction } from "./acp";

/** What "Refresh tools & prompt" changed. */
export interface RefreshPrefixResult {
  changed: boolean;
  prompt_changed: boolean;
  added_tools: string[];
  removed_tools: string[];
  updated_tools: string[];
  /** An older chat without a bot keeps its prompt; only its tools are refreshed. */
  prompt_kept: boolean;
  detail: SessionDetail;
}
export { acp, ACP_AGENTS_CHANGED } from "./acp";
export { handoff } from "./handoff";
export { worktrees, WORKTREES_CHANGED } from "./worktrees";

export const attachmentUrl = (id: string) => `/api/attachments/${encodeURIComponent(id)}`;

export const attachments = {
  /**
   * One file per request, so each thumbnail can succeed, fail and retry on its own.
   * `ephemeral`: for a private chat (#278), which takes its files along when it is erased.
   */
  upload: async (file: File, ephemeral = false): Promise<UploadedAttachment> => {
    const form = new FormData();
    form.append("files", file, file.name);
    const res = await fetch(`/api/attachments${ephemeral ? "?ephemeral=true" : ""}`, { method: "POST", body: form });
    if (!res.ok) {
      const err = await res.json().catch(() => ({ error: res.statusText }));
      throw new ApiError(err.error ?? `HTTP ${res.status}`, res.status);
    }
    return ((await res.json()) as { attachments: UploadedAttachment[] }).attachments[0];
  },
};

/** Query string of the defined fields. */
const sessionQuery = (fields: object) =>
  new URLSearchParams(Object.entries(fields).flatMap(([k, v]) => (v === undefined ? [] : [[k, String(v)]]))).toString();

export const sessions = {
  /** One page of the matching sessions, pinned ones first, then newest first. */
  page: (query: SessionPageQuery) => request<SessionPage>("GET", `/sessions?paged=true&${sessionQuery(query)}`),
  groups: (query: SessionGroupsQuery) => request<SessionGroups>("GET", `/sessions/groups?${sessionQuery(query)}`),
  search: (q: string, limit = 50) =>
    request<SessionSearchResult[]>("GET", `/sessions/search?q=${encodeURIComponent(q)}&limit=${limit}`),
  fork: (id: string, req: ForkSessionRequest = {}) =>
    request<SessionDetail>("POST", `/sessions/${id}/fork`, req),
  editMessage: (id: string, seq: number, req: EditMessageRequest) =>
    request<SessionDetail>("POST", `/sessions/${id}/messages/${seq}/edit`, req),
  regenerateMessage: (id: string, seq: number, req: RegenerateMessageRequest = {}) =>
    request<SessionDetail>("POST", `/sessions/${id}/messages/${seq}/regenerate`, req),
  branches: (id: string) =>
    request<SessionBranchesResponse>("GET", `/sessions/${id}/branches`),
  switchBranch: (id: string, target_session_id: string) =>
    request<SessionDetail>("POST", `/sessions/${id}/branches/switch`, { target_session_id }),
  /** The complete snapshot. */
  get: (id: string) => request<SessionDetail>("GET", `/sessions/${id}`),
  /** A snapshot with only the latest messages; `since` keeps everything from that seq on. */
  getTail: (id: string, tail: number, since?: number) =>
    request<SessionDetail>("GET", `/sessions/${id}?tail=${tail}${since == null ? "" : `&since=${since}`}`),
  messages: (id: string, beforeSeq: number, limit: number) =>
    request<MessagePage>("GET", `/sessions/${id}/messages?before_seq=${beforeSeq}&limit=${limit}`),
  create: (req: CreateSessionRequest) => request<SessionDetail>("POST", "/sessions", req),
  patch: (
    id: string,
    req: {
      title?: string;
      approval_policy?: ApprovalPolicy;
      reasoning_effort?: ReasoningEffort;
      model?: string;
      enabled_server_tools?: ServerToolConfig;
      pinned?: boolean;
      archived?: boolean;
      /** Switches an ACP session's mode (#118). */
      acp_mode?: string;
      /** Sets ACP session config options: option id → value id or boolean. */
      acp_config?: Record<string, string | boolean>;
    },
  ) => request<SessionDetail>("PATCH", `/sessions/${id}`, req),
  remove: (id: string) => request<void>("DELETE", `/sessions/${id}`),
  regenerateTitle: (id: string) => request<SessionDetail>("POST", `/sessions/${id}/title/regenerate`),
  /** "Refresh tools & prompt": rebuilds an idle chat's frozen prefix (409 while it works). */
  refreshPrefix: (id: string) => request<RefreshPrefixResult>("POST", `/sessions/${id}/refresh-prefix`),
  setMode: (id: string, mode: SessionMode) => request<SessionDetail>("PATCH", `/sessions/${id}/mode`, { mode }),
  resolvePlan: (id: string, callId: string, req: ResolvePlanRequest) =>
    request<SessionDetail>("POST", `/sessions/${id}/plan-review/${encodeURIComponent(callId)}/resolve`, req),
  /** `json` (default) is the debug export; `md` is clean Markdown with optional blocks (#72). */
  exportUrl: (id: string, opts: ExportOptions = {}) => {
    const q = new URLSearchParams({ format: opts.format ?? "json" });
    if (opts.format === "md") {
      if (opts.includeThinking) q.set("include_thinking", "true");
      if (opts.includeTools) q.set("include_tools", "true");
      if (opts.turns) q.set("turns", opts.turns.join(","));
      if (opts.redact) q.set("redact", "true");
    }
    return `/api/sessions/${id}/export?${q}`;
  },
  /** The conversation as Markdown text (for the clipboard). */
  exportMarkdown: async (id: string, opts: Omit<ExportOptions, "format"> = {}) => {
    const res = await fetch(sessions.exportUrl(id, { ...opts, format: "md" }));
    if (!res.ok) {
      const err = await res.json().catch(() => ({ error: res.statusText }));
      throw new ApiError(err.error ?? `HTTP ${res.status}`, res.status);
    }
    return res.text();
  },
  input: (id: string, input: InputRequest) => request<void>("POST", `/sessions/${id}/input`, input),
  /** Answers a running tool's question: `{"action": "accept", "content": {...}}`, `decline` or `cancel`. */
  answerElicitation: (id: string, requestId: string, answer: unknown) =>
    request<void>("POST", `/sessions/${id}/elicitations/${encodeURIComponent(requestId)}`, answer),
  cancel: (id: string) => request<void>("POST", `/sessions/${id}/cancel`),
  retry: (id: string) => request<void>("POST", `/sessions/${id}/retry`),
  disconnectAcp: (id: string, body?: { force?: boolean }) =>
    request<SessionDetail>("POST", `/sessions/${id}/acp/disconnect`, body ?? {}),
  controlAcpGoal: (id: string, action: GoalAction) =>
    request<SessionDetail>("POST", `/sessions/${id}/acp/goal`, action),
  eventsUrl: (id: string) => `/api/sessions/${id}/events`,
  toolOutput: (id: string, outputId: string) =>
    request<ToolOutputView>("GET", `/sessions/${id}/tool-outputs/${encodeURIComponent(outputId)}`),
  children: (id: string) => request<SessionSummary[]>("GET", `/sessions/${id}/children`),
  files: (id: string, q = "", limit = 30) =>
    request<WorkspaceFileEntry[]>("GET", `/sessions/${id}/files?q=${encodeURIComponent(q)}&limit=${limit}`),
  contextProviders: (id: string) => request<ContextProvider[]>("GET", `/sessions/${id}/context-providers`),
  resolveContext: (id: string, mention: string, refresh = false) =>
    request<ResolvedContext>("POST", `/sessions/${id}/context/resolve`, { mention, refresh }),
  mentionCandidates: (q = "", opts?: { projectId?: string | null; exclude?: string; limit?: number }) => {
    const params = new URLSearchParams();
    if (q) params.set("q", q);
    if (opts?.projectId) params.set("project_id", opts.projectId);
    if (opts?.exclude) params.set("exclude", opts.exclude);
    params.set("limit", String(opts?.limit ?? 10));
    return request<SessionMentionCandidate[]>("GET", `/sessions/mention-candidates?${params.toString()}`);
  },
  bgTasks: (id: string) =>
    request<{ tasks: BgTaskSummary[] }>("GET", `/sessions/${id}/bg-tasks`),
  bgTaskOutput: (id: string, taskId: string, offset = 0, maxBytes = 16384) =>
    request<BgTaskRead>("GET", `/sessions/${id}/bg-tasks/${encodeURIComponent(taskId)}/output?offset=${offset}&max_bytes=${maxBytes}`),
  bgTaskStreamUrl: (id: string, taskId: string, offset?: number) =>
    `/api/sessions/${id}/bg-tasks/${encodeURIComponent(taskId)}/stream${offset != null ? `?offset=${offset}` : ""}`,
  stopBgTask: (id: string, taskId: string) =>
    request<BgTaskSummary>("POST", `/sessions/${id}/bg-tasks/${encodeURIComponent(taskId)}/stop`),
  readWorkspaceFile: (id: string, path: string) =>
    request<WorkspaceFileContent>("GET", `/sessions/${id}/workspace-file?path=${encodeURIComponent(path)}`),
  writeWorkspaceFile: (id: string, path: string, content: string) =>
    request<WorkspaceFileWriteResponse>("POST", `/sessions/${id}/workspace-file`, { path, content }),
  /** A live canvas file (`render_canvas(path=…)`); with the current `etag`, `content` is left out when unchanged. */
  canvasFile: (id: string, path: string, root?: string, etag?: string) => {
    const q = new URLSearchParams({ path });
    if (root) q.set("root", root);
    if (etag) q.set("etag", etag);
    return request<{ root: string; path: string; etag: string; size_bytes: number; content?: string }>(
      "GET",
      `/sessions/${encodeURIComponent(id)}/canvas/file?${q}`,
    );
  },
  /** Resolved source of one canvas version, fetched on demand when outside the loaded message window. */
  canvasContent: (id: string, canvasId: string, version?: number) => {
    const q = version != null ? `?v=${version}` : "";
    return request<CanvasContentResponse>(
      "GET",
      `/sessions/${encodeURIComponent(id)}/canvas/content/${encodeURIComponent(canvasId)}${q}`,
    );
  },
};

/** Configuration backup & restore (#72). */
export const configBackup = {
  exportUrl: (opts: { includeSecrets: boolean; includeMemories: boolean }) =>
    `/api/config/export?include_secrets=${opts.includeSecrets}&include_memories=${opts.includeMemories}`,
  /** `bundle` is the file's raw JSON text. */
  import: async (bundle: string, strategy: ConflictStrategy, dryRun: boolean) => {
    const res = await fetch(`/api/config/import?strategy=${strategy}&dry_run=${dryRun}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: bundle,
    });
    if (!res.ok) {
      const err = await res.json().catch(() => ({ error: res.statusText }));
      throw new ApiError(err.error ?? `HTTP ${res.status}`, res.status);
    }
    return (await res.json()) as ConfigImportReport;
  },
};

/** Local SQLite storage & FTS5 indexing settings (#231). */
export interface StorageSettings {
  fts_include_tools: boolean;
}

export type WebSearchProvider = "auto" | "duckduckgo" | "tavily" | "brave" | "searxng" | "serper" | "google" | "disabled";

/** The built-in `web_search` tool's backend (#262); `api_key` comes back masked. */
export interface WebSearchSettings {
  provider: WebSearchProvider;
  api_key?: string | null;
  api_key_source: import("./types").SecretSource;
  base_url?: string | null;
  /** Google Custom Search's Search Engine ID (`cx`). */
  search_engine_id?: string | null;
}

export interface WebSearchInput {
  provider?: WebSearchProvider;
  /** Empty or the masked value keeps the stored key. */
  api_key?: string;
  clear_api_key?: boolean;
  base_url?: string;
  /** Empty removes it. */
  search_engine_id?: string;
}

export const webSearchSettings = {
  get: () => request<WebSearchSettings>("GET", "/settings/web-search"),
  update: (body: WebSearchInput) => request<WebSearchSettings>("PUT", "/settings/web-search", body),
  /** One search with the saved settings, or with unsaved ones. */
  test: (body: WebSearchInput = {}) =>
    request<{ ok: boolean; backend?: string | null; results: number; error?: string | null }>("POST", "/settings/web-search/test", body),
};

export interface RuntimeCheck {
  found: boolean;
  path?: string | null;
  install_url: string;
}

/** Whether a local connector can start here (#262): its runtime, and Chrome for the browser. */
export const appsPreflight = (runtime: string, chrome: boolean) =>
  request<{ ok: boolean; runtime: RuntimeCheck; chrome?: RuntimeCheck | null }>("GET", `/apps/preflight?runtime=${encodeURIComponent(runtime)}&chrome=${chrome}`);

export const storageSettings = {
  get: () => request<StorageSettings>("GET", "/storage/settings"),
  update: (body: StorageSettings) => request<StorageSettings>("PUT", "/storage/settings", body),
};

export const terminals = {
  config: () => request<TerminalConfig>("GET", "/terminal/config"),
  list: (sessionId: string) => request<TerminalInfo[]>("GET", `/terminal/sessions?session_id=${encodeURIComponent(sessionId)}`),
  open: (sessionId: string, root: string | null, cols: number, rows: number) =>
    request<TerminalInfo>("POST", "/terminal/sessions", { session_id: sessionId, root: root || undefined, cols, rows }),
  close: (termId: string) => request<void>("DELETE", `/terminal/sessions/${encodeURIComponent(termId)}`),
  buffer: (termId: string) =>
    request<{ term_id: string; text: string; bytes: number }>("GET", `/terminal/sessions/${encodeURIComponent(termId)}/buffer`),
  takeover: (termId: string, locked?: boolean) =>
    request<TerminalInfo>("POST", `/terminal/sessions/${encodeURIComponent(termId)}/takeover`, locked === undefined ? {} : { locked }),
  kill: (termId: string) =>
    request<TerminalInfo>("POST", `/terminal/sessions/${encodeURIComponent(termId)}/kill`, {}),
  release: (termId: string) =>
    request<TerminalInfo>("POST", `/terminal/sessions/${encodeURIComponent(termId)}/release`, {}),
  /** WebSocket URL for attaching to a terminal (same origin as the page). */
  wsUrl: (termId: string) => {
    const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
    return `${proto}//${window.location.host}/api/terminal/ws?term_id=${encodeURIComponent(termId)}`;
  },
};

export const commands = {
  list: () => request<CommandInfo[]>("GET", "/commands"),
  run: (
    name: string,
    sessionId?: string | null,
    args?: string,
    opts?: { prompt_arguments?: Record<string, string>; mode?: "expand" | "send" },
  ) =>
    request<CommandResult>("POST", "/commands/run", {
      session_id: sessionId ?? undefined,
      name,
      arguments: args || undefined,
      prompt_arguments: opts?.prompt_arguments,
      mode: opts?.mode,
    }),
};

export const memories = {
  search: (q = "", filter: { tag?: string; category?: MemoryCategory | ""; bot?: string } = {}) => {
    const params = new URLSearchParams({ q });
    for (const [k, v] of Object.entries(filter)) if (v) params.set(k, v);
    return request<Memory[]>("GET", `/memories?${params}`);
  },
  create: (m: Partial<Memory>) => request<Memory>("POST", "/memories", m),
  update: (id: string, m: Partial<Memory>) => request<Memory>("PUT", `/memories/${id}`, m),
  remove: (id: string) => request<void>("DELETE", `/memories/${id}`),
};

export const providers = {
  list: () => request<Provider[]>("GET", "/providers"),
  create: (input: ProviderInput) => request<Provider>("POST", "/providers", input),
  update: (id: string, input: ProviderInput) => request<Provider>("PUT", `/providers/${id}`, input),
  remove: (id: string) => request<void>("DELETE", `/providers/${id}`),
  /** Tests the saved provider with optional unsaved overrides, or an unsaved form (`id` null). */
  test: (id: string | null, input: ProviderInput = {}) =>
    request<ProviderTest>("POST", id ? `/providers/${id}/test` : "/providers/test", input),
  /** Model ids the provider offers (`id` null: an unsaved form). */
  models: (id: string | null, input?: ProviderInput) =>
    request<{ models: string[] }>("POST", id ? `/providers/${id}/models` : "/providers/models", input ?? {}),
  /** OpenRouter routing candidates; with an `author/slug` model, also the providers serving it. */
  openrouterProviders: (id: string | null, input: ProviderInput, model?: string) =>
    request<{ providers: { slug: string; name: string }[]; endpoints: { provider_name: string; tag?: string; quantization?: string }[] }>(
      "POST",
      `${id ? `/providers/${id}` : "/providers"}/openrouter/providers${model ? `?model=${encodeURIComponent(model)}` : ""}`,
      input,
    ),
};

export const mcpServers = {
  list: () => request<McpServer[]>("GET", "/mcp-servers"),
  create: (input: McpServerInput) => request<McpServer>("POST", "/mcp-servers", input),
  update: (id: string, input: McpServerInput) => request<McpServer>("PUT", `/mcp-servers/${id}`, input),
  remove: (id: string) => request<void>("DELETE", `/mcp-servers/${id}`),
  /** `timeoutSecs`: per-request wait (a first `npx` / `uvx` start downloads its package). */
  test: (id: string | null, input: McpServerInput = {}, timeoutSecs?: number) =>
    request<McpTest>("POST", `${id ? `/mcp-servers/${id}/test` : "/mcp-servers/test"}${timeoutSecs ? `?timeout_secs=${timeoutSecs}` : ""}`, input),
  callTool: (id: string, tool_name: string, args: unknown, timeout_ms?: number) =>
    request<ToolCallResult>("POST", `/mcp-servers/${id}/tools/call`, {
      tool_name,
      arguments: args,
      timeout_ms,
    }),
};

export const oauth = {
  status: (id: string) => request<OAuthStatus | null>("GET", `/mcp-servers/${id}/oauth`),
  start: (id: string) => request<{ authorization_url: string; state: string }>("POST", `/mcp-servers/${id}/oauth/start`),
  disconnect: (id: string) => request<void>("POST", `/mcp-servers/${id}/oauth/disconnect`),
};

export const skills = {
  list: () => request<Skill[]>("GET", "/skills"),
  create: (input: SkillInput) => request<Skill>("POST", "/skills", input),
  update: (id: string, input: SkillInput) => request<Skill>("PUT", `/skills/${encodeURIComponent(id)}`, input),
  remove: (id: string) => request<void>("DELETE", `/skills/${encodeURIComponent(id)}`),
  reload: () => request<SkillsReload>("POST", "/skills/reload"),
  versions: (id: string) => request<SkillVersion[]>("GET", `/skills/${encodeURIComponent(id)}/versions`),
  restore: (id: string, version: number) => request<Skill>("POST", `/skills/${encodeURIComponent(id)}/versions/${version}/restore`),
  settings: () => request<SkillSettings>("GET", "/skills/settings"),
  saveSettings: (s: SkillSettings) => request<SkillSettings>("PUT", "/skills/settings", s),
  /** Skills that MCP servers offer, and whether they are approved. */
  mcp: (refresh = false) => request<McpSkillList>("GET", `/mcp-skills${refresh ? "?refresh=true" : ""}`),
  mcpPreview: (serverId: string, uri: string) =>
    request<McpSkillPreview>("GET", `/mcp-skills/preview?server_id=${encodeURIComponent(serverId)}&uri=${encodeURIComponent(uri)}`),
  approveMcp: (serverId: string, uri: string, fingerprint: string) =>
    request<McpSkillView[]>("POST", "/mcp-skills/approve", { server_id: serverId, uri, fingerprint }),
  revokeMcp: (serverId: string, uri: string) => request<McpSkillView[]>("POST", "/mcp-skills/revoke", { server_id: serverId, uri }),
};

export const presets = {
  list: () => request<Preset[]>("GET", "/presets"),
  create: (input: PresetInput) => request<Preset>("POST", "/presets", input),
  update: (id: string, input: PresetInput) => request<Preset>("PUT", `/presets/${id}`, input),
  remove: (id: string) => request<void>("DELETE", `/presets/${id}`),
  /** The scene the bot made for itself; `version` only makes browsers load a new one. */
  sceneUrl: (id: string, version: number) => `/api/presets/${id}/scene?v=${version}`,
};

export {
  library,
  LIBRARY_CHANGED,
  notifyLibraryChanged,
  invalidateLibraryCache,
  getCachedLibraryItem,
} from "./library";
export type {
  LibraryKind,
  LibraryNotebook,
  LibrarySection,
  LibraryNotebookNode,
  LibraryTree,
  LibraryItemSummary,
  LibraryItemDetail,
  LibraryVersionMeta,
  LibraryVersionDetail,
  LibrarySearchHit,
  LibraryItemPage,
  RecentCanvasEntry,
  LibraryPatch,
  LibraryListParams,
} from "./library";
