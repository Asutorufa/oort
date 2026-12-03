/** Git worktree isolated sessions (#106). */

import { request } from "./client";

export interface BranchInfo {
  name: string;
  sha: string;
}

export interface RepoInfo {
  toplevel: string;
  current_branch: string | null;
  head: string | null;
  branches: BranchInfo[];
  is_linked_worktree: boolean;
}

/** `GET /api/git/repo`: whether a local folder can be isolated in a worktree. */
export interface RepoProbe {
  is_git_repo: boolean;
  repo?: RepoInfo;
  /** The folder is the repository's top level (isolation needs that). */
  is_toplevel: boolean;
  /** Where worktrees of this repository go. */
  worktree_dir?: string;
}

export type WorktreeStatusName = "active" | "merged" | "removed" | "orphaned";

export interface SessionWorktree {
  id: string;
  session_id: string;
  root_alias: string;
  project_id: string | null;
  source_repo_path: string;
  worktree_path: string;
  branch_name: string;
  base_ref: string;
  base_commit_sha: string;
  ssh_host_id: string | null;
  status: WorktreeStatusName;
  created_at: string;
  cleaned_at: string | null;
}

/** A session's worktree and where it stands against its base branch. */
export interface WorktreeStatus extends SessionWorktree {
  exists: boolean;
  dirty_files: string[];
  ahead: number;
  behind: number;
  head: string | null;
  target_exists: boolean;
}

export type MergeMode = "squash" | "merge" | "ff-only" | "cherry-pick";
export const MERGE_MODES: MergeMode[] = ["squash", "merge", "ff-only", "cherry-pick"];

export interface MergeResult {
  merged: boolean;
  conflicts?: string[];
  commit?: string;
  detail?: string;
  cleaned_up: boolean;
  worktree: WorktreeStatus | null;
}

export interface WorktreeListItem extends SessionWorktree {
  exists: boolean;
  disk_bytes: number;
  dirty: boolean;
  session_title: string | null;
  session_count: number;
}

export interface WorktreeList {
  worktrees: WorktreeListItem[];
  base_dir: string;
  total_bytes: number;
}

/** Fired after a worktree was merged, discarded or cleaned up, so other views reload. */
export const WORKTREES_CHANGED = "oort:worktrees-changed";
const changed = <T>(v: T): T => {
  window.dispatchEvent(new Event(WORKTREES_CHANGED));
  return v;
};

export const worktrees = {
  probe: (path: string) => request<RepoProbe>("GET", `/git/repo?path=${encodeURIComponent(path)}`),
  status: (sessionId: string) =>
    request<{ worktree: WorktreeStatus | null }>("GET", `/sessions/${sessionId}/worktree`),
  merge: (
    sessionId: string,
    body: { mode: MergeMode; commit_message?: string; commit_uncommitted?: boolean; cleanup_after?: boolean; target?: string },
  ) => request<MergeResult>("POST", `/sessions/${sessionId}/worktree/merge`, body).then(changed),
  discard: (sessionId: string, body: { force?: boolean; keep_branch?: boolean } = {}) =>
    request<{ removed: boolean; branch_deleted: boolean }>("POST", `/sessions/${sessionId}/worktree/discard`, body).then(changed),
  list: () => request<WorktreeList>("GET", "/worktrees"),
  prune: () => request<{ orphaned: number; pruned_repos: number }>("POST", "/worktrees/prune").then(changed),
  remove: (id: string, force = false) =>
    request<{ removed: boolean; branch_deleted: boolean }>("DELETE", `/worktrees/${id}${force ? "?force=true" : ""}`).then(changed),
};

/** `1.2 MB` style size. */
export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[i]}`;
}
