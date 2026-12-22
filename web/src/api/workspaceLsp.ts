import { request } from "./client";

/** Code navigation and language server features of the workspace editor (#240, #268). */

export interface DefinitionLocation {
  root: string;
  path: string;
  line: number;
  col: number;
  preview?: string;
  /** Caller or callee (call hierarchy). */
  label?: string;
}

export interface DefinitionResponse {
  locations: DefinitionLocation[];
  source: "lsp" | "import" | "heuristic" | "none";
  server?: string;
  truncated?: boolean;
}

/** An editor document, with its unsaved buffer. */
export interface LspDocumentRef {
  root?: string;
  worktree?: string;
  path: string;
  content?: string;
}

export interface LspPosition extends LspDocumentRef {
  line: number;
  col: number;
  symbol?: string;
  line_text?: string;
}

export type NavKind =
  | "definition"
  | "references"
  | "implementation"
  | "type_definition"
  | "incoming_calls"
  | "outgoing_calls";

export interface LspFeatures {
  references: boolean;
  implementation: boolean;
  type_definition: boolean;
  call_hierarchy: boolean;
  hover: boolean;
  document_symbols: boolean;
  workspace_symbols: boolean;
  formatting: boolean;
  rename: boolean;
}

export interface LspDiagnostic {
  line: number;
  col: number;
  end_line: number;
  end_col: number;
  severity: "error" | "warning" | "info" | "hint";
  message: string;
  source?: string;
  code?: string;
}

export interface LspSyncResponse {
  /** `none`: no language server, navigation is heuristic. */
  status: "none" | "failed" | "busy" | "ready";
  server?: string;
  message?: string;
  token: string;
  features: LspFeatures;
  diagnostics: LspDiagnostic[];
}

export interface SymbolEntry {
  name: string;
  kind: string;
  container?: string;
  depth: number;
  root: string;
  path: string;
  line: number;
  col: number;
}

export interface RenameSymbolResponse {
  ok: boolean;
  files: { root: string; path: string; etag: string; edits: number }[];
}

const post = <T>(sessionId: string, what: string, body: unknown, signal?: AbortSignal) =>
  request<T>("POST", `/sessions/${encodeURIComponent(sessionId)}/workspace/${what}`, body, signal);

export const workspaceLsp = {
  navigate: (sessionId: string, kind: NavKind, at: LspPosition, signal?: AbortSignal) =>
    kind === "definition" || kind === "references"
      ? post<DefinitionResponse>(sessionId, kind, at, signal)
      : post<DefinitionResponse>(sessionId, "navigate", { ...at, kind }, signal),

  /** `since` (the last token) waits for news; `refresh` says files changed outside the editor. */
  sync: (sessionId: string, doc: LspDocumentRef & { since?: string; refresh?: boolean }, signal?: AbortSignal) =>
    post<LspSyncResponse>(sessionId, "lsp/sync", doc, signal),

  close: (sessionId: string, doc: LspDocumentRef) => post<{ ok: boolean }>(sessionId, "lsp/close", doc),

  hover: (sessionId: string, at: LspPosition, signal?: AbortSignal) =>
    post<{ contents?: string }>(sessionId, "hover", at, signal),

  /** The outline of the document, or with `query` the matching symbols of its project. */
  symbols: (sessionId: string, doc: LspDocumentRef & { query?: string }, signal?: AbortSignal) =>
    post<{ symbols: SymbolEntry[] }>(sessionId, "symbols", doc, signal),

  format: (sessionId: string, doc: LspDocumentRef) =>
    post<{ content: string; changed: boolean }>(sessionId, "format", doc),

  /** Without `new_name` only checks that the symbol can be renamed; with it, writes the files. */
  renameSymbol: (sessionId: string, at: LspPosition & { new_name?: string }) =>
    post<RenameSymbolResponse>(sessionId, "rename-symbol", at),
};
