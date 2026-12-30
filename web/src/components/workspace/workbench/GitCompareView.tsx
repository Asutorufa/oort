import { useEffect, useState } from "react";
import {
  workspaceWorkbench,
  type GitBranchEntry,
  type GitCommitFile,
  type GitCompareResponse,
  type GitDiffResponse,
} from "../../../api/workspaceWorkbench";
import { errorText } from "../../../api";
import { useT } from "../../../i18n";
import { Spinner } from "../../../brand/Icons";
import { Select } from "../../ui";
import { DiffHunkLines, DiffModeToggle } from "./DiffHunkLines";
import { FileNodeIcon } from "./treeIcons";
import { useDiffViewMode } from "./workbenchPrefs";

export function CompareFileList({
  compare,
  loading,
  branches,
  baseRef,
  onBaseChange,
  activeFile,
  onSelectFile,
}: {
  compare: GitCompareResponse | null;
  loading: boolean;
  branches: GitBranchEntry[];
  baseRef: string;
  onBaseChange: (nextBase: string) => void;
  activeFile: GitCommitFile | null;
  onSelectFile: (file: GitCommitFile) => void;
}) {
  const t = useT();
  const baseOptions = branches.map((b) => ({ value: b.name, label: b.name }));
  if (baseRef && !baseOptions.some((o) => o.value === baseRef)) {
    baseOptions.unshift({ value: baseRef, label: baseRef });
  }

  return (
    <div className="wb-compare-sidebar">
      <div className="wb-compare-base-row">
        <span className="wb-compare-base-label">{t("wb.compareBase")}</span>
        <Select
          value={baseRef}
          onChange={onBaseChange}
          ariaLabel={t("wb.compareBase")}
          align="stretch"
          options={baseOptions.length > 0 ? baseOptions : [{ value: baseRef || "main", label: baseRef || "main" }]}
        />
      </div>
      {compare && (
        <div className="wb-compare-summary mono">
          <span>{t("wb.compareCommitsAhead", { count: compare.commits_ahead, base: compare.base })}</span>
          <span className="wb-compare-stat">
            <span className="wb-stat-add">+{compare.additions}</span>
            <span className="wb-stat-del">-{compare.deletions}</span>
          </span>
        </div>
      )}
      <div className="wb-git-changes-scroll">
        {loading && !compare ? (
          <div className="wb-tree-empty">
            <Spinner size={14} />
          </div>
        ) : !compare || compare.files.length === 0 ? (
          <div className="wb-tree-empty">
            {t("wb.compareNoChanges", { base: compare?.base ?? (baseRef || "main") })}
          </div>
        ) : (
          <div className="wb-git-group-list">
            {compare.files.map((f) => {
              const sel = activeFile?.path === f.path && activeFile?.orig_path === f.orig_path;
              const name = f.path.split("/").pop() ?? f.path;
              return (
                <button
                  key={`${f.orig_path ?? ""}:${f.path}`}
                  type="button"
                  aria-current={sel ? "page" : undefined}
                  className={`wb-commit-file ${sel ? "selected" : ""}`}
                  title={f.orig_path ? `${f.orig_path} → ${f.path}` : f.path}
                  onClick={() => onSelectFile(f)}
                >
                  <span className="wb-commit-file-name">
                    <FileNodeIcon name={name} />
                    <span className="mono">{f.path}</span>
                  </span>
                  <span className={`wb-git-badge st-${f.status.toLowerCase()}`}>{f.status}</span>
                </button>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}

export function CompareFileDiffView({
  sessionId,
  root,
  worktreeId,
  baseRef,
  activeFile,
  hasFiles,
  onError,
}: {
  sessionId: string;
  root: string;
  worktreeId?: string;
  baseRef: string;
  activeFile: GitCommitFile | null;
  /** Without files the list says so; this side stays empty. */
  hasFiles: boolean;
  onError: (msg: string) => void;
}) {
  const t = useT();
  const [diff, setDiff] = useState<GitDiffResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [viewMode, setViewMode] = useDiffViewMode();

  useEffect(() => {
    if (!activeFile || !baseRef) {
      setDiff(null);
      return;
    }
    let cancelled = false;
    setLoading(true);
    workspaceWorkbench
      .gitDiff(sessionId, {
        root: root || undefined,
        worktree: worktreeId,
        path: activeFile.path,
        base: baseRef,
      })
      .then((res) => {
        if (!cancelled) setDiff(res);
      })
      .catch((e) => {
        if (!cancelled) onError(errorText(e));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [sessionId, root, worktreeId, baseRef, activeFile, onError]);

  if (!activeFile) {
    return hasFiles ? <div className="wb-editor-empty">{t("wb.clickFileForDiff")}</div> : null;
  }

  return (
    <div className="wb-diff-pane">
      <div className="wb-diff-bar">
        <span className="wb-diff-title mono" title={activeFile.path}>
          {activeFile.orig_path ? `${activeFile.orig_path} → ${activeFile.path}` : activeFile.path} · vs. {baseRef}
        </span>
        <div className="wb-diff-controls">
          <DiffModeToggle
            value={viewMode}
            onChange={setViewMode}
            unifiedLabel={t("wb.unified")}
            splitLabel={t("wb.split")}
          />
        </div>
      </div>
      <div className="wb-diff-scroll">
        {loading ? (
          <div className="wb-editor-empty">
            <Spinner size={16} />
          </div>
        ) : activeFile.binary ? (
          <div className="wb-editor-empty">{t("wb.binaryDiff")}</div>
        ) : !diff || diff.hunks.length === 0 ? (
          <div className="wb-editor-empty">{t("wb.noHunkPreview")}</div>
        ) : (
          diff.hunks.map((hunk) => (
            <div key={hunk.index} className="wb-hunk">
              <div className="wb-hunk-head">
                <span className="wb-hunk-hdr mono">{hunk.header}</span>
              </div>
              <DiffHunkLines hunk={hunk} viewMode={viewMode} path={activeFile.path} />
            </div>
          ))
        )}
      </div>
    </div>
  );
}
