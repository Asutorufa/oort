/** Sharing (#305): cleaned snapshots, share files and read-only links. */
import { ApiError, request } from "./client";
import type { ApprovalPolicy, ConflictStrategy } from "./types";

/** The appearance a page is made in: the app's own, in either mode. */
export interface ShareLook {
  mode: "light" | "dark";
  theme: string;
  surface: string;
  lang: string;
}
export type ShareTools = "hide" | "summary" | "full";

export interface ShareOptions {
  /** The turns to include, by the `seq` they start with; `null`: all of them. */
  turns: number[] | null;
  include_thinking: boolean;
  tools: ShareTools;
  redact_paths: boolean;
  look: ShareLook;
  show_model: boolean;
  show_header: boolean;
  show_footer: boolean;
}

export type CanvasShareKind = "html" | "svg" | "mermaid" | "markdown";

/** The cells of a table widget as they are shown. */
export interface ShareTable {
  columns: string[];
  rows: { cells: string[]; detail?: string }[];
}

/** What to share. The server reads and cleans it itself; only what the browser draws is sent along. */
export type ShareSource =
  | { type: "conversation"; session_id: string; options: ShareOptions; diagrams?: Record<string, string>; widgets?: Record<string, string>; tables?: Record<string, ShareTable> }
  | { type: "canvas"; session_id: string; canvas_id: string; version?: number; look?: ShareLook; image?: string; diagrams?: Record<string, string> }
  | { type: "inline"; session_id?: string; title?: string; kind: CanvasShareKind; content: string; look?: ShareLook; image?: string; diagrams?: Record<string, string> }
  | { type: "bundle"; bundle: ShareBundle; look?: ShareLook };

export interface CanvasSnapshot {
  id: string;
  title: string;
  kind: CanvasShareKind;
  version: number;
  content: string;
  look: ShareLook;
  image?: string;
  diagrams?: Record<string, string>;
  exported_at?: number;
}

export type ShareBlock =
  | { type: "text"; text: string; sources?: { title: string; url: string }[] }
  | { type: "thinking"; text: string }
  | { type: "tool"; name: string; hint?: string; arguments?: string; result?: string; is_error: boolean }
  | { type: "image"; name: string; data_url?: string }
  | { type: "file"; name: string; size?: number }
  | { type: "canvas"; call_id: string; canvas: CanvasSnapshot; height?: number }
  | { type: "widget"; call_id: string; title: string; widget_type: string; spec: unknown; image?: string }
  | { type: "answer"; lines: string[] };

export interface ShareTurn {
  seq: number;
  role: "user" | "assistant";
  blocks: ShareBlock[];
}

export interface ConversationSnapshot {
  title: string;
  model?: string;
  created_at: number;
  look: ShareLook;
  turns: ShareTurn[];
}

export type ShareKind = "bot" | "preset" | "prompt_template";

export interface AgentPayload {
  system_prompt: string;
  model: { vendor?: string; model: string; reasoning_effort: string };
  builtin_groups: string[];
  mcp_servers: string[];
  skills: string[];
  approval_policy: string;
  session_mode: string;
  visuals: string;
  persona?: {
    display_name: string;
    bio: string;
    avatar_kind?: "emoji" | "icon" | "image";
    avatar_ref?: string;
    memory_scope: string;
    allowed_tools?: string[];
    allowed_mcp_servers?: string[];
    accent?: string;
    chat_scene?: string;
  };
}

export interface PromptPayload {
  prompt: string;
  argument_hint?: string;
  suggested_tools: string[];
}

/** A `.oort-share.json` file. */
export interface ShareBundle {
  schema_version: number;
  kind: ShareKind;
  meta: { name: string; description: string; author?: string; tags: string[]; exported_at: string };
  payload: AgentPayload | PromptPayload;
  dependencies: { skills: string[]; mcp_servers: string[] };
}

export interface ShareGrants {
  builtin_groups: string[];
  mcp_servers: string[];
  skills: string[];
  approval_policy?: ApprovalPolicy;
}

export interface ShareImport {
  bundle: ShareBundle;
  strategy: ConflictStrategy;
  name?: string;
  provider_id?: string;
  model?: string;
  grants: ShareGrants;
}

/** One thing a share file asks for by name. */
export interface ShareWanted {
  name: string;
  available: boolean;
  sensitive: boolean;
  granted: boolean;
}

export interface ShareImportReport {
  dry_run: boolean;
  kind: ShareKind;
  action: "create" | "overwrite" | "rename" | "skip";
  name: string;
  conflict: boolean;
  provider?: { provider_id: string | null; model: string; same_vendor: boolean };
  builtin_groups: ShareWanted[];
  mcp_servers: ShareWanted[];
  skills: ShareWanted[];
  requested_approval?: string;
  approval_policy?: ApprovalPolicy;
  id?: string;
}

/** A read-only link. */
export interface SharedLink {
  id: string;
  token: string;
  kind: string;
  title: string;
  size_bytes: number;
  created_at: number;
  expires_at: number | null;
  revoked_at: number | null;
}

async function send(path: string, body: BodyInit, type: string): Promise<Response> {
  const res = await fetch(`/api${path}`, { method: "POST", headers: { "content-type": type }, body });
  if (!res.ok) {
    const err = await res.json().catch(() => ({ error: res.statusText }));
    throw new ApiError(err.error ?? `HTTP ${res.status}`, res.status);
  }
  return res;
}

export const share = {
  conversation: async (source: Extract<ShareSource, { type: "conversation" }>, signal?: AbortSignal) =>
    (await request<{ type: "conversation"; data: ConversationSnapshot }>("POST", "/share/preview", source, signal)).data,
  canvas: async (source: Extract<ShareSource, { type: "canvas" | "inline" }>) => (await request<{ type: "canvas"; data: CanvasSnapshot }>("POST", "/share/preview", source)).data,
  /** One self-contained page. */
  html: async (source: ShareSource) => (await send("/share/html", JSON.stringify(source), "application/json")).text(),
  bundle: (kind: ShareKind, id: string) => request<ShareBundle>("GET", `/share/bundle/${kind}/${encodeURIComponent(id)}`),
  /** Reads a share file or a PNG card. */
  decode: async (file: Blob | string): Promise<{ bundle: ShareBundle; ignored: string[] }> => (await send("/share/decode", file, "application/octet-stream")).json(),
  /** Puts `bundle` into a picture (base64 PNG). */
  card: async (png: string, bundle: ShareBundle) => (await send("/share/card", JSON.stringify({ png, bundle }), "application/json")).blob(),
  /** A picture of another site or an attachment as a data URL; `null` when the server cannot read it. */
  picture: async (url: string) => (await request<{ data_url: string | null }>("POST", "/share/picture", { url })).data_url,
  import: (body: ShareImport, dryRun: boolean) => request<ShareImportReport>("POST", `/share/import?dry_run=${dryRun}`, body),
};

export const shareLinks = {
  list: () => request<SharedLink[]>("GET", "/shares"),
  create: (source: ShareSource, expiresAt: number | null) => request<SharedLink>("POST", "/shares", { source, expires_at: expiresAt }),
  setExpiry: (id: string, expiresAt: number | null) => request<void>("PATCH", `/shares/${id}`, { expires_at: expiresAt }),
  revoke: (id: string) => request<void>("POST", `/shares/${id}/revoke`),
  remove: (id: string) => request<void>("DELETE", `/shares/${id}`),
  url: (link: Pick<SharedLink, "token">) => `${window.location.origin}/s/${link.token}`,
};
