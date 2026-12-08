import { useEffect, useState } from "react";
import {
  workspaceWorkbench,
  type GitCommitFile,
  type GitCommitFileDiffResponse,
  type GitLogEntry,
  type GitShowResponse,
} from "../../../api/workspaceWorkbench";
import { errorText } from "../../../api";
import { useT } from "../../../i18n";
import { CopyIcon, SearchIcon } from "../../../brand/Icons";
import { useDiffViewMode } from "./workbenchPrefs";
import { DiffHunkLines, DiffModeToggle } from "./DiffHunkLines";
import { ChevIcon, CtxIcon, FileNodeIcon } from "./treeIcons";

/** Left-aligned commit cards with SHA / SHA-or-subject search (Stitch "Git Commit History"). */
export function CommitHistoryList({
  commits,
  selectedSha,
  onSelect,
  onCollapse,
}: {
  commits: GitLogEntry[];
  selectedSha: string | null;
  onSelect: (sha: string) => void;
  /** When set, shows the Stitch "collapse commit list" button next to the search box. */
  onCollapse?: () => void;
}) {
  const t = useT();
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  const visible = q
    ? commits.filter(
        (c) =>
          c.subject.toLowerCase().includes(q) ||
          c.sha.toLowerCase().startsWith(q) ||
          c.author.toLowerCase().includes(q),
      )
    : commits;

  return (
    <>
      <div className="wb-history-search-wrap">
        <label className="wb-history-search">
          <SearchIcon size={14} />
          <input
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t("wb.searchCommits")}
            aria-label={t("wb.searchCommits")}
          />
        </label>
        {onCollapse && (
          <button
            type="button"
            className="wb-square-btn"
            title={t("wb.collapseCommitList")}
            aria-label={t("wb.collapseCommitList")}
            onClick={onCollapse}
          >
            <CtxIcon kind="panelClose" />
          </button>
        )}
      </div>
      <div className="wb-commit-list">
        {visible.length === 0 ? (
          <div className="wb-tree-empty">{t("wb.noCommits")}</div>
        ) : (
          visible.map((c) => {
            const active = c.sha === selectedSha;
            return (
              <button
                key={c.sha}
                type="button"
                className={`wb-commit-card ${active ? "selected" : ""}`}
                onClick={() => onSelect(c.sha)}
                title={c.subject}
              >
                <span className="wb-commit-subj">{c.subject}</span>
                <span className="wb-commit-meta">
                  <span className="wb-commit-meta-left">
                    <span className="wb-commit-sha mono">{c.short_sha}</span>
                    <span className="wb-commit-author">
                      {c.author} · {c.relative_date}
                    </span>
                  </span>
                  <span className="wb-commit-files mono">{t("wb.filesCount", { count: c.files_changed })}</span>
                </span>
              </button>
            );
          })
        )}
      </div>
    </>
  );
}

function fileStatusClass(status: string): string {
  return `st-${status.toLowerCase()}`;
}

/** Commit summary + changed files + per-file diff (right side of the history view). */
export function CommitDetailView({
  sessionId,
  root,
  sha,
  onError,
  onToast,
  onExpandSidebar,
}: {
  sessionId: string;
  root: string;
  sha: string;
  onError: (msg: string) => void;
  onToast: (msg: string) => void;
  /** When set (commit list collapsed), shows the "expand commit list" button before the title. */
  onExpandSidebar?: () => void;
}) {
  const t = useT();
  const [detail, setDetail] = useState<GitShowResponse | null>(null);
  const [activeFile, setActiveFile] = useState<GitCommitFile | null>(null);
  const [fileDiff, setFileDiff] = useState<GitCommitFileDiffResponse | null>(null);
  const [loadingDiff, setLoadingDiff] = useState(false);
  const [viewMode, setViewMode] = useDiffViewMode();
  const [filesOpen, setFilesOpen] = useState(true);

  useEffect(() => {
    let cancelled = false;
    setDetail(null);
    setActiveFile(null);
    setFileDiff(null);
    workspaceWorkbench
      .gitShow(sessionId, sha, root || undefined)
      .then((res) => {
        if (cancelled) return;
        setDetail(res);
        setActiveFile(res.files[0] ?? null);
      })
      .catch((e) => {
        if (!cancelled) onError(errorText(e));
      });
    return () => {
      cancelled = true;
    };
  }, [sessionId, sha, root, onError]);

  useEffect(() => {
    if (!activeFile || !detail) return;
    let cancelled = false;
    setLoadingDiff(true);
    workspaceWorkbench
      .gitCommitFileDiff(sessionId, {
        sha: detail.sha,
        path: activeFile.path,
        orig_path: activeFile.orig_path,
        root: root || undefined,
      })
      .then((res) => {
        if (!cancelled) setFileDiff(res);
      })
      .catch((e) => {
        if (!cancelled) onError(errorText(e));
      })
      .finally(() => {
        if (!cancelled) setLoadingDiff(false);
      });
    return () => {
      cancelled = true;
    };
  }, [sessionId, root, detail, activeFile, onError]);

  if (!detail) {
    return <div className="wb-editor-empty">…</div>;
  }

  const copySha = () => {
    void navigator.clipboard
      ?.writeText(detail.sha)
      .then(() => onToast(t("wb.copied")))
      .catch(() => undefined);
  };

  return (
    <div className="wb-commit-detail">
      <div className="wb-commit-summary">
        <div className="wb-commit-summary-top">
          <div className="wb-commit-title-wrap">
            {onExpandSidebar && (
              <button
                type="button"
                className="wb-square-btn sm"
                title={t("wb.expandCommitList")}
                aria-label={t("wb.expandCommitList")}
                onClick={onExpandSidebar}
              >
                <CtxIcon kind="panelOpen" />
              </button>
            )}
            <h2 className="wb-commit-title">{detail.subject}</h2>
          </div>
          <button type="button" className="wb-btn-outline wb-sha-copy mono" onClick={copySha} title={t("wb.copySha")}>
            <CopyIcon size={13} />
            <span>{detail.short_sha}</span>
          </button>
        </div>
        <div className="wb-commit-summary-meta">
          <span>
            {detail.author} · {detail.relative_date} · {t("wb.filesChanged", { count: detail.files.length })}
          </span>
          <span className="wb-commit-stat mono">
            <span className="add">+{detail.additions}</span>
            <span className="del">-{detail.deletions}</span>
          </span>
        </div>
        {detail.body && <pre className="wb-commit-body">{detail.body}</pre>}
      </div>

      <div className={`wb-commit-files-box ${filesOpen ? "" : "collapsed"}`}>
        <div className="wb-commit-files-head">
          <button
            type="button"
            className="wb-commit-files-toggle"
            aria-expanded={filesOpen}
            onClick={() => setFilesOpen((v) => !v)}
          >
            <ChevIcon open={filesOpen} />
            <span>{t("wb.changedFiles", { count: detail.files.length })}</span>
          </button>
          <span className="wb-commit-files-hint">{t("wb.clickFileForDiff")}</span>
        </div>
        {filesOpen && (
          <div className="wb-commit-file-list">
            {detail.files.map((f) => {
              const sel = activeFile?.path === f.path;
              return (
                <button
                  key={`${f.orig_path ?? ""}:${f.path}`}
                  type="button"
                  className={`wb-commit-file ${sel ? "selected" : ""}`}
                  title={f.orig_path ? `${f.orig_path} → ${f.path}` : f.path}
                  onClick={() => setActiveFile(f)}
                >
                  <span className="wb-commit-file-name">
                    <FileNodeIcon name={f.path.split("/").pop() ?? f.path} />
                    <span className="mono">{f.path}</span>
                  </span>
                  <span className="wb-commit-file-stat mono">
                    <span className="add">+{f.additions}</span>
                    <span className={f.deletions > 0 ? "del" : "zero"}>-{f.deletions}</span>
                    <span className={`wb-git-badge ${fileStatusClass(f.status)}`}>{f.status}</span>
                  </span>
                </button>
              );
            })}
          </div>
        )}
      </div>

      {activeFile && (
        <div className="wb-diff-pane">
          <div className="wb-diff-bar">
            <span className="wb-diff-title mono">
              {activeFile.path} @ {detail.short_sha}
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
          {loadingDiff ? (
            <div className="wb-editor-empty">…</div>
          ) : activeFile.binary ? (
            <div className="wb-editor-empty">{t("wb.binaryDiff")}</div>
          ) : !fileDiff || fileDiff.hunks.length === 0 ? (
            <div className="wb-editor-empty">{t("wb.noChanges")}</div>
          ) : (
            <div className="wb-diff-scroll">
              {fileDiff.hunks.map((hunk) => (
                <div key={hunk.index} className="wb-hunk">
                  <div className="wb-hunk-head">
                    <span className="wb-hunk-hdr mono">{hunk.header}</span>
                  </div>
                  <DiffHunkLines hunk={hunk} viewMode={viewMode} path={activeFile.path} />
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
