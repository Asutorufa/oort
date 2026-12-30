import { ApiError, request } from "./client";

export type LibraryKind = "markdown" | "html" | "svg" | "mermaid";

export interface LibraryNotebook {
  id: string;
  name: string;
  icon: string;
  color: string;
  project_id?: string | null;
  is_inbox: boolean;
  sort_order: number;
  created_at: number;
  updated_at: number;
}

export interface LibrarySection {
  id: string;
  notebook_id: string;
  name: string;
  color: string;
  is_default: boolean;
  sort_order: number;
  item_count: number;
  created_at: number;
  updated_at: number;
}

export interface LibraryNotebookNode extends LibraryNotebook {
  item_count: number;
  sections: LibrarySection[];
}

export interface LibraryTree {
  notebooks: LibraryNotebookNode[];
  total_items: number;
  pinned_items: number;
  recent_canvases_count: number;
}

export interface LibraryItemSummary {
  id: string;
  section_id: string;
  notebook_id: string;
  notebook_name: string;
  section_name: string;
  parent_id?: string | null;
  title: string;
  kind: LibraryKind;
  excerpt: string;
  current_version: number;
  pinned: boolean;
  tags: string[];
  source_session_id?: string | null;
  source_canvas_id?: string | null;
  source_bot_id?: string | null;
  updated_by: "user" | "agent";
  sort_order: number;
  created_at: number;
  updated_at: number;
}

export interface LibraryItemDetail extends LibraryItemSummary {
  content: string;
  state_json?: string | null;
}

export interface LibraryVersionMeta {
  item_id: string;
  version: number;
  summary: string;
  author_kind: "user" | "agent";
  session_id?: string | null;
  content_bytes: number;
  created_at: number;
}

export interface LibraryVersionDetail extends LibraryVersionMeta {
  content: string;
}

export interface LibrarySearchHit extends LibraryItemSummary {
  snippet: string;
}

export interface LibraryItemPage {
  items: LibraryItemSummary[];
  next_cursor?: string | null;
  has_more: boolean;
}

export interface RecentCanvasEntry {
  session_id: string;
  session_title: string;
  canvas_id: string;
  title: string;
  kind: LibraryKind;
  latest_version: number;
  bot_id?: string | null;
  updated_at: number;
  library_item_id?: string | null;
  library_item_version?: number | null;
}

export interface LibraryPatch {
  search: string;
  replace: string;
}

export interface LibraryListParams {
  notebook_id?: string;
  section_id?: string;
  project_id?: string;
  kind?: LibraryKind | "";
  pinned?: boolean;
  tag?: string;
  bot_id?: string;
  cursor?: string;
  limit?: number;
}

const LIBRARY_CHANGED = "oort:library-changed";
/** What changed: a list of items, or also the tree (notebooks, sections and their counts). */
export interface LibraryChange {
  tree: boolean;
}
let pendingChange: LibraryChange | null = null;

/** Tells every view that the library changed. A batch of moves or deletes is one change. */
export function notifyLibraryChanged(tree = true) {
  if (pendingChange) {
    pendingChange.tree ||= tree;
    return;
  }
  pendingChange = { tree };
  window.setTimeout(() => {
    const detail = pendingChange;
    pendingChange = null;
    window.dispatchEvent(new CustomEvent(LIBRARY_CHANGED, { detail }));
  }, 80);
}

/** Calls back on every change; returns the way to stop. */
export function onLibraryChanged(cb: (change: LibraryChange) => void): () => void {
  const listener = (e: Event) => cb((e as CustomEvent<LibraryChange>).detail);
  window.addEventListener(LIBRARY_CHANGED, listener);
  return () => window.removeEventListener(LIBRARY_CHANGED, listener);
}

// Small client-side LRU cache keyed by item id with ETag for instant re-opens.
const MAX_CACHE = 30;
const itemCache = new Map<string, { etag: string | null; detail: LibraryItemDetail }>();

function cachePut(id: string, etag: string | null, detail: LibraryItemDetail) {
  itemCache.delete(id);
  itemCache.set(id, { etag, detail });
  if (itemCache.size > MAX_CACHE) {
    const oldest = itemCache.keys().next().value;
    if (oldest !== undefined) itemCache.delete(oldest);
  }
}

export function invalidateLibraryCache(id?: string) {
  if (id) itemCache.delete(id);
  else itemCache.clear();
}

export function getCachedLibraryItem(id: string): LibraryItemDetail | null {
  return itemCache.get(id)?.detail ?? null;
}

function buildQuery(params: Record<string, string | number | boolean | undefined | null>): string {
  const sp = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null && v !== "" && v !== false) {
      sp.set(k, String(v));
    }
  }
  const s = sp.toString();
  return s ? `?${s}` : "";
}

export const library = {
  tree: () => request<LibraryTree>("GET", "/library/tree"),

  createNotebook: (body: { name: string; icon?: string; color?: string; project_id?: string | null }) =>
    request<LibraryNotebookNode>("POST", "/library/notebooks", body).then((r) => {
      notifyLibraryChanged();
      return r;
    }),

  updateNotebook: (
    id: string,
    body: { name?: string; icon?: string; color?: string; project_id?: string | null; sort_order?: number },
  ) =>
    request<LibraryNotebook>("PUT", `/library/notebooks/${encodeURIComponent(id)}`, body).then((r) => {
      notifyLibraryChanged();
      return r;
    }),

  deleteNotebook: (id: string) =>
    request<void>("DELETE", `/library/notebooks/${encodeURIComponent(id)}`).then(() => {
      invalidateLibraryCache();
      notifyLibraryChanged();
    }),

  createSection: (body: { notebook_id: string; name: string; color?: string }) =>
    request<LibrarySection>("POST", "/library/sections", body).then((r) => {
      notifyLibraryChanged();
      return r;
    }),

  updateSection: (id: string, body: { name?: string; color?: string; notebook_id?: string; sort_order?: number }) =>
    request<LibrarySection>("PUT", `/library/sections/${encodeURIComponent(id)}`, body).then((r) => {
      notifyLibraryChanged();
      return r;
    }),

  deleteSection: (id: string) =>
    request<void>("DELETE", `/library/sections/${encodeURIComponent(id)}`).then(() => {
      invalidateLibraryCache();
      notifyLibraryChanged();
    }),

  listItems: (params: LibraryListParams = {}, signal?: AbortSignal) =>
    request<LibraryItemPage>(
      "GET",
      `/library/items${buildQuery({
        notebook_id: params.notebook_id,
        section_id: params.section_id,
        project_id: params.project_id,
        kind: params.kind,
        pinned: params.pinned ? "true" : undefined,
        tag: params.tag,
        bot_id: params.bot_id,
        cursor: params.cursor,
        limit: params.limit,
      })}`,
      undefined,
      signal,
    ),

  searchItems: (
    params: { q: string; kind?: LibraryKind | ""; notebook_id?: string; section_id?: string; limit?: number },
    signal?: AbortSignal,
  ) =>
    request<LibrarySearchHit[]>(
      "GET",
      `/library/items/search${buildQuery({
        q: params.q,
        kind: params.kind,
        notebook_id: params.notebook_id,
        section_id: params.section_id,
        limit: params.limit,
      })}`,
      undefined,
      signal,
    ),

  byCanvas: (sessionId: string, canvasId: string) =>
    request<LibraryItemSummary | null>(
      "GET",
      `/library/items/by-canvas${buildQuery({ session_id: sessionId, canvas_id: canvasId })}`,
    ),

  getItem: async (id: string, signal?: AbortSignal): Promise<LibraryItemDetail> => {
    const cached = itemCache.get(id);
    const headers: Record<string, string> = {};
    if (cached?.etag) headers["If-None-Match"] = cached.etag;
    const res = await fetch(`/api/library/items/${encodeURIComponent(id)}`, {
      method: "GET",
      headers,
      signal,
    });
    if (res.status === 304 && cached) {
      cachePut(id, cached.etag, cached.detail);
      return cached.detail;
    }
    if (!res.ok) {
      const err = await res.json().catch(() => ({ error: res.statusText }));
      throw new ApiError(err.error ?? `HTTP ${res.status}`, res.status);
    }
    const detail = (await res.json()) as LibraryItemDetail;
    cachePut(id, res.headers.get("ETag"), detail);
    return detail;
  },

  createItem: (body: {
    section_id?: string;
    notebook?: string;
    section?: string;
    parent_id?: string | null;
    title: string;
    kind?: LibraryKind;
    content: string;
    pinned?: boolean;
    tags?: string[];
    source_session_id?: string;
    source_canvas_id?: string;
    source_bot_id?: string;
    summary?: string;
    state_json?: string;
  }) =>
    request<LibraryItemDetail>("POST", "/library/items", body).then((detail) => {
      cachePut(detail.id, null, detail);
      notifyLibraryChanged();
      return detail;
    }),

  updateItem: (
    id: string,
    body: {
      section_id?: string;
      parent_id?: string | null;
      title?: string;
      pinned?: boolean;
      tags?: string[];
      sort_order?: number;
      content?: string;
      patches?: LibraryPatch[];
      append?: string;
      prepend?: string;
      base_version?: number;
      summary?: string;
      force_new_version?: boolean;
    },
  ) =>
    request<LibraryItemDetail>("PUT", `/library/items/${encodeURIComponent(id)}`, body).then((detail) => {
      cachePut(detail.id, null, detail);
      notifyLibraryChanged("section_id" in body || "pinned" in body);
      return detail;
    }),

  deleteItem: (id: string) =>
    request<void>("DELETE", `/library/items/${encodeURIComponent(id)}`).then(() => {
      invalidateLibraryCache(id);
      notifyLibraryChanged();
    }),

  listVersions: (id: string) => request<LibraryVersionMeta[]>("GET", `/library/items/${encodeURIComponent(id)}/versions`),

  getVersion: (id: string, version: number) =>
    request<LibraryVersionDetail>("GET", `/library/items/${encodeURIComponent(id)}/versions/${version}`),

  restoreVersion: (id: string, version: number) =>
    request<LibraryItemDetail>("POST", `/library/items/${encodeURIComponent(id)}/versions/${version}/restore`).then((detail) => {
      cachePut(detail.id, null, detail);
      notifyLibraryChanged(false);
      return detail;
    }),

  saveState: (id: string, stateJson: string) =>
    request<void>("PUT", `/library/items/${encodeURIComponent(id)}/state`, { state_json: stateJson }).then(() => {
      const cached = itemCache.get(id);
      if (cached) {
        cached.detail = { ...cached.detail, state_json: stateJson };
      }
    }),

  recentCanvases: (limit = 50) =>
    request<RecentCanvasEntry[]>("GET", `/library/recent-canvases${buildQuery({ limit })}`),

  promoteCanvas: (body: {
    session_id: string;
    canvas_id: string;
    /** The version to save; the latest when left out. */
    version?: number;
    section_id?: string;
    notebook?: string;
    section?: string;
    title?: string;
    state_json?: string;
  }) =>
    request<LibraryItemDetail>("POST", "/library/promote-canvas", body).then((detail) => {
      cachePut(detail.id, null, detail);
      notifyLibraryChanged();
      return detail;
    }),
};
