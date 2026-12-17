import { ApiError, request } from "./client";

export interface WorkbenchRootInfo {
  alias: string;
  label: string;
  path: string;
  is_primary: boolean;
  read_only: boolean;
  ssh_host?: string;
  is_git_repo: boolean;
  branch?: string;
}

export interface TreeEntry {
  name: string;
  path: string;
  is_dir: boolean;
  size_bytes: number;
  ignored: boolean;
  git_status?: string;
}

export interface TreeResponse {
  root: string;
  path: string;
  read_only: boolean;
  entries: TreeEntry[];
}

export interface WorkbenchFileResponse {
  root: string;
  path: string;
  content: string;
  etag: string;
  size_bytes: number;
  mtime_ms?: number;
  is_binary: boolean;
  truncated: boolean;
  read_only: boolean;
  image_data_url?: string;
}

export interface WriteFileResponse {
  root: string;
  path: string;
  etag: string;
  size_bytes: number;
  mtime_ms?: number;
}

export interface EtagConflictPayload {
  current_etag: string;
  current_content: string;
  mtime_ms?: number;
}

export class EtagConflictError extends ApiError {
  constructor(
    message: string,
    readonly conflict: EtagConflictPayload,
  ) {
    super(message, 409);
  }
}

export interface GitStatusEntry {
  path: string;
  status: string;
  orig_path?: string;
}

export interface GitStatusResponse {
  root: string;
  is_git_repo: boolean;
  read_only: boolean;
  branch?: string;
  upstream?: string;
  head_sha?: string;
  ahead: number;
  behind: number;
  staged: GitStatusEntry[];
  unstaged: GitStatusEntry[];
  untracked: GitStatusEntry[];
}

export interface DiffLine {
  kind: "context" | "add" | "del";
  old_line?: number;
  new_line?: number;
  text: string;
}

export interface DiffHunk {
  index: number;
  header: string;
  old_start: number;
  old_count: number;
  new_start: number;
  new_count: number;
  patch: string;
  lines: DiffLine[];
}

export interface GitDiffResponse {
  root: string;
  path: string;
  staged: boolean;
  diff: string;
  truncated: boolean;
  hunks: DiffHunk[];
}

export interface GitBranchEntry {
  name: string;
  current: boolean;
  worktree_id?: string;
  worktree_path?: string;
  is_other_worktree: boolean;
}

export interface GitBranchesResponse {
  current?: string;
  branches: GitBranchEntry[];
}

export interface GitWorktreeEntry {
  id: string;
  path: string;
  label: string;
  branch?: string;
  head_sha?: string;
  detached: boolean;
  is_main: boolean;
  is_current_session: boolean;
  locked: boolean;
  prunable: boolean;
  oort_session_id?: string;
  oort_session_title?: string;
  oort_session_running: boolean;
  base_ref?: string;
}

export interface GitWorktreesResponse {
  root: string;
  worktrees: GitWorktreeEntry[];
}

export interface GitCompareResponse {
  root: string;
  base: string;
  merge_base: string;
  head_branch?: string;
  commits_ahead: number;
  files: GitCommitFile[];
  additions: number;
  deletions: number;
}

export interface GitLogEntry {
  sha: string;
  short_sha: string;
  subject: string;
  author: string;
  relative_date: string;
  files_changed: number;
  insertions: number;
  deletions: number;
}

export interface GitCommitFile {
  path: string;
  orig_path?: string;
  status: string;
  additions: number;
  deletions: number;
  binary: boolean;
}

export interface GitShowResponse {
  sha: string;
  short_sha: string;
  subject: string;
  body: string;
  author: string;
  relative_date: string;
  parents: string[];
  files: GitCommitFile[];
  additions: number;
  deletions: number;
}

export interface GitCommitFileDiffResponse {
  sha: string;
  path: string;
  diff: string;
  truncated: boolean;
  hunks: DiffHunk[];
}

export interface DefinitionLocation {
  root: string;
  path: string;
  line: number;
  col: number;
  preview?: string;
}

export interface DefinitionResponse {
  locations: DefinitionLocation[];
  source: "lsp" | "import" | "heuristic" | "none";
  server?: string;
}

function qs(params: Record<string, string | boolean | number | undefined | null>): string {
  const sp = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null && v !== "") sp.set(k, String(v));
  }
  const s = sp.toString();
  return s ? `?${s}` : "";
}

export const workspaceWorkbench = {
  roots: (sessionId: string) =>
    request<{ roots: WorkbenchRootInfo[] }>("GET", `/sessions/${encodeURIComponent(sessionId)}/workspace/roots`),

  tree: (
    sessionId: string,
    opts: { root?: string; worktree?: string; path?: string; includeHidden?: boolean; includeGit?: boolean },
  ) =>
    request<TreeResponse>(
      "GET",
      `/sessions/${encodeURIComponent(sessionId)}/workspace/tree${qs({
        root: opts.root,
        worktree: opts.worktree,
        path: opts.path ?? "",
        include_hidden: opts.includeHidden ? "true" : "false",
        include_git: opts.includeGit === false ? "false" : "true",
      })}`,
    ),

  readFile: (sessionId: string, path: string, root?: string, worktree?: string) =>
    request<WorkbenchFileResponse>(
      "GET",
      `/sessions/${encodeURIComponent(sessionId)}/workspace/file${qs({ root, worktree, path })}`,
    ),

  writeFile: async (
    sessionId: string,
    body: { root?: string; worktree?: string; path: string; content: string; expected_etag?: string },
  ): Promise<WriteFileResponse> => {
    const res = await fetch(`/api/sessions/${encodeURIComponent(sessionId)}/workspace/file`, {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    });
    if (res.status === 409) {
      const data = (await res.json().catch(() => ({}))) as { error?: string; conflict?: EtagConflictPayload };
      if (data.conflict) {
        throw new EtagConflictError(data.error ?? "File modified externally", data.conflict);
      }
      throw new ApiError(data.error ?? "Conflict", 409);
    }
    if (!res.ok) {
      const err = (await res.json().catch(() => ({ error: res.statusText }))) as { error?: string };
      throw new ApiError(err.error ?? `HTTP ${res.status}`, res.status);
    }
    return (await res.json()) as WriteFileResponse;
  },

  createFile: (sessionId: string, body: { root?: string; worktree?: string; path: string; content?: string }) =>
    request<WriteFileResponse>("POST", `/sessions/${encodeURIComponent(sessionId)}/workspace/file`, body),

  mkdir: (sessionId: string, body: { root?: string; worktree?: string; path: string }) =>
    request<{ ok: boolean; path: string }>("POST", `/sessions/${encodeURIComponent(sessionId)}/workspace/mkdir`, body),

  rename: (sessionId: string, body: { root?: string; worktree?: string; from: string; to: string }) =>
    request<{ ok: boolean; path: string }>("POST", `/sessions/${encodeURIComponent(sessionId)}/workspace/rename`, body),

  copy: (sessionId: string, body: { root?: string; worktree?: string; from: string; to: string }) =>
    request<{ ok: boolean; path: string }>("POST", `/sessions/${encodeURIComponent(sessionId)}/workspace/copy`, body),

  deleteEntry: (sessionId: string, opts: { root?: string; worktree?: string; path: string; recursive?: boolean }) =>
    request<{ ok: boolean; path: string }>(
      "DELETE",
      `/sessions/${encodeURIComponent(sessionId)}/workspace/entry${qs({
        root: opts.root,
        worktree: opts.worktree,
        path: opts.path,
        recursive: opts.recursive ? "true" : "false",
      })}`,
    ),

  downloadUrl: (sessionId: string, path: string, root?: string, worktree?: string) =>
    `/api/sessions/${encodeURIComponent(sessionId)}/workspace/download${qs({ root, worktree, path })}`,

  /** Streams the raw file body (no base64, no in-memory copy) to the workspace (#247). */
  uploadFile: async (
    sessionId: string,
    opts: { root?: string; worktree?: string; path: string },
    file: Blob,
  ): Promise<WriteFileResponse> => {
    const res = await fetch(
      `/api/sessions/${encodeURIComponent(sessionId)}/workspace/upload${qs({
        root: opts.root,
        worktree: opts.worktree,
        path: opts.path,
      })}`,
      { method: "POST", headers: { "content-type": "application/octet-stream" }, body: file },
    );
    if (!res.ok) {
      const err = (await res.json().catch(() => ({ error: res.statusText }))) as { error?: string };
      throw new ApiError(err.error ?? `HTTP ${res.status}`, res.status);
    }
    return (await res.json()) as WriteFileResponse;
  },

  gitStatus: (sessionId: string, root?: string, worktree?: string) =>
    request<GitStatusResponse>(
      "GET",
      `/sessions/${encodeURIComponent(sessionId)}/workspace/git/status${qs({ root, worktree })}`,
    ),

  gitDiff: (sessionId: string, opts: { root?: string; worktree?: string; path: string; staged?: boolean; base?: string }) =>
    request<GitDiffResponse>(
      "GET",
      `/sessions/${encodeURIComponent(sessionId)}/workspace/git/diff${qs({
        root: opts.root,
        worktree: opts.worktree,
        path: opts.path,
        staged: opts.staged ? "true" : "false",
        base: opts.base,
      })}`,
    ),

  gitStage: (
    sessionId: string,
    body: { root?: string; worktree?: string; paths?: string[]; all?: boolean; patch?: string },
  ) => request<{ ok: boolean }>("POST", `/sessions/${encodeURIComponent(sessionId)}/workspace/git/stage`, body),

  gitUnstage: (
    sessionId: string,
    body: { root?: string; worktree?: string; paths?: string[]; all?: boolean; patch?: string },
  ) => request<{ ok: boolean }>("POST", `/sessions/${encodeURIComponent(sessionId)}/workspace/git/unstage`, body),

  gitDiscard: (
    sessionId: string,
    body: { root?: string; worktree?: string; paths?: string[]; patch?: string; untracked?: boolean },
  ) => request<{ ok: boolean }>("POST", `/sessions/${encodeURIComponent(sessionId)}/workspace/git/discard`, body),

  gitCommit: (sessionId: string, body: { root?: string; worktree?: string; message: string; amend?: boolean }) =>
    request<{ ok: boolean; sha?: string; output: string }>(
      "POST",
      `/sessions/${encodeURIComponent(sessionId)}/workspace/git/commit`,
      body,
    ),

  gitCommitMessage: (sessionId: string, root?: string, worktree?: string) =>
    request<{ message: string; source: "ai" | "fallback" }>(
      "POST",
      `/sessions/${encodeURIComponent(sessionId)}/workspace/git/commit-message`,
      { root, worktree },
    ),

  gitBranches: (sessionId: string, root?: string, worktree?: string) =>
    request<GitBranchesResponse>(
      "GET",
      `/sessions/${encodeURIComponent(sessionId)}/workspace/git/branches${qs({ root, worktree })}`,
    ),

  gitWorktrees: (sessionId: string, root?: string) =>
    request<GitWorktreesResponse>(
      "GET",
      `/sessions/${encodeURIComponent(sessionId)}/workspace/git/worktrees${qs({ root })}`,
    ),

  gitCheckout: (sessionId: string, body: { root?: string; worktree?: string; branch: string; create?: boolean }) =>
    request<{ ok: boolean; output?: string }>(
      "POST",
      `/sessions/${encodeURIComponent(sessionId)}/workspace/git/checkout`,
      body,
    ),

  gitSync: (sessionId: string, body: { root?: string; worktree?: string; action: "fetch" | "pull" | "push" }) =>
    request<{ ok: boolean; output?: string }>(
      "POST",
      `/sessions/${encodeURIComponent(sessionId)}/workspace/git/sync`,
      body,
    ),

  gitLog: (
    sessionId: string,
    root?: string,
    limit = 30,
    opts?: { worktree?: string; refName?: string },
  ) =>
    request<{ commits: GitLogEntry[] }>(
      "GET",
      `/sessions/${encodeURIComponent(sessionId)}/workspace/git/log${qs({
        root,
        worktree: opts?.worktree,
        limit,
        ref_name: opts?.refName,
      })}`,
    ),

  gitShow: (sessionId: string, sha: string, root?: string, worktree?: string) =>
    request<GitShowResponse>(
      "GET",
      `/sessions/${encodeURIComponent(sessionId)}/workspace/git/show${qs({ root, worktree, sha })}`,
    ),

  gitCommitFileDiff: (
    sessionId: string,
    params: { sha: string; path: string; orig_path?: string; root?: string; worktree?: string },
  ) =>
    request<GitCommitFileDiffResponse>(
      "GET",
      `/sessions/${encodeURIComponent(sessionId)}/workspace/git/commit-file-diff${qs(params)}`,
    ),
  gitCompare: (sessionId: string, opts: { root?: string; worktree?: string; base?: string }) =>
    request<GitCompareResponse>(
      "GET",
      `/sessions/${encodeURIComponent(sessionId)}/workspace/git/compare${qs(opts)}`,
    ),
  definition: (
    sessionId: string,
    body: {
      root?: string;
      path: string;
      line: number;
      col: number;
      symbol?: string;
      line_text?: string;
      content?: string;
    },
  ) =>
    request<DefinitionResponse>(
      "POST",
      `/sessions/${encodeURIComponent(sessionId)}/workspace/definition`,
      body,
    ),
};
