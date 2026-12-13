/** Project-level persistent documents and FTS5 knowledge base (#109). */

import { ApiError, request } from "./client";

export { highlightRuns, looksLikeSecret } from "../lib/projectDocText";

export type ProjectDocStatus = "indexing" | "ready" | "error";

export interface ProjectDocument {
  id: string;
  project_id: string;
  filename: string;
  title: string;
  mime_type: string;
  /** `markdown`, `text`, `html`, `pdf` or `note`. */
  kind: string;
  sha256: string;
  size_bytes: number;
  status: ProjectDocStatus;
  error_message?: string | null;
  chunk_count: number;
  char_count: number;
  created_at: string;
  updated_at: string;
}

export interface ProjectDocumentList {
  documents: ProjectDocument[];
  usage: { bytes: number; chunks: number; documents: number };
  limits: { max_document_bytes: number; max_project_bytes: number };
}

export interface ProjectDocUploadResult {
  documents: ProjectDocument[];
  duplicates: ProjectDocument[];
}

export interface ProjectDocSearchHit {
  document_id: string;
  filename: string;
  chunk_index: number;
  locator: string;
  snippet: string;
  /** `[start, end)` code-point ranges of the matches inside `snippet`. */
  highlights: [number, number][];
  /** Relevance relative to the best hit (1.0). */
  score: number;
}

export interface ProjectDocChunk {
  chunk_index: number;
  locator: string;
  content: string;
  char_offset: number;
  token_estimate: number;
}

/** Dispatched on `window` whenever a project's documents change. */
export const PROJECT_DOCS_CHANGED = "oort:project-docs-changed";

const seg = encodeURIComponent;
const changed = () => window.dispatchEvent(new Event(PROJECT_DOCS_CHANGED));

export const projectDocs = {
  list: (projectId: string) => request<ProjectDocumentList>("GET", `/projects/${seg(projectId)}/documents`),
  upload: async (projectId: string, files: File[], opts: { allowSecrets?: boolean } = {}) => {
    const form = new FormData();
    for (const f of files) form.append("files", f, f.name);
    const q = opts.allowSecrets ? "?allow_secrets=1" : "";
    const res = await fetch(`/api/projects/${seg(projectId)}/documents${q}`, { method: "POST", body: form });
    if (!res.ok) {
      const err = await res.json().catch(() => ({ error: res.statusText }));
      throw new ApiError(err.error ?? `HTTP ${res.status}`, res.status);
    }
    changed();
    return (await res.json()) as ProjectDocUploadResult;
  },
  addNote: async (projectId: string, title: string, content: string) => {
    const res = await request<ProjectDocUploadResult>("POST", `/projects/${seg(projectId)}/documents/notes`, {
      title,
      content,
    });
    changed();
    return res;
  },
  search: (projectId: string, query: string, opts: { documentId?: string; limit?: number } = {}) =>
    request<{ hits: ProjectDocSearchHit[] }>("POST", `/projects/${seg(projectId)}/documents/search`, {
      query,
      document_id: opts.documentId ?? null,
      limit: opts.limit ?? 10,
    }),
  chunks: (projectId: string, docId: string, start = 0, count = 20) =>
    request<{ document: ProjectDocument; chunks: ProjectDocChunk[] }>(
      "GET",
      `/projects/${seg(projectId)}/documents/${seg(docId)}/chunks?start=${start}&count=${count}`,
    ),
  remove: async (projectId: string, docId: string) => {
    await request<void>("DELETE", `/projects/${seg(projectId)}/documents/${seg(docId)}`);
    changed();
  },
};
