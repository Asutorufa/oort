import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  workspaceWorkbench,
  type GitBranchEntry,
  type GitCommitFile,
  type GitCommitFileDiffResponse,
  type GitLogEntry,
  type GitShowResponse,
} from "../../../api/workspaceWorkbench";
import { errorText } from "../../../api";
import { useT } from "../../../i18n";
import { ChevronDown, ChevronRightIcon, CopyIcon, SearchIcon, Spinner } from "../../../brand/Icons";
import { collapse, fadeSlow, instantCollapse, unfold } from "../../../lib/motion";
import { paneSliding } from "../../../lib/paneSlide";
import { Select } from "../../ui";
import { useDiffViewMode } from "./workbenchPrefs";
import { DiffHunkLines, DiffModeToggle } from "./DiffHunkLines";
import { CtxIcon, FileNodeIcon } from "./treeIcons";

function fileStatusClass(status: string): string {
  return `st-${status.toLowerCase()}`;
}

/** Compact two-line accordion commit list with nested per-commit changed files (Stitch "Git Commit History"). */
export function CommitHistoryList({
  commits,
  selectedSha,
  expandedSha,
  activeDetail,
  loadingDetail,
  activeFile,
  branches = [],
  historyRef = "",
  onHistoryRefChange,
  onSelectCommit,
  onSelectFile,
  onCollapse,
}: {
  commits: GitLogEntry[];
  selectedSha: string | null;
  expandedSha: string | null;
  activeDetail: GitShowResponse | null;
  loadingDetail: boolean;
  activeFile: GitCommitFile | null;
  branches?: GitBranchEntry[];
  historyRef?: string;
  onHistoryRefChange?: (refName: string) => void;
  onSelectCommit: (sha: string) => void;
  onSelectFile: (file: GitCommitFile) => void;
  /** When set, shows the Stitch "collapse commit list" button next to the search box. */
  onCollapse?: () => void;
}) {
  const t = useT();
  const reduced = useReducedMotion();
  const move = reduced ? { duration: 0 } : unfold;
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

  const refOptions = [
    { value: "", label: t("wb.historyRefHead") },
    { value: "__all__", label: t("wb.historyRefAll") },
    ...branches.map((b) => ({ value: b.name, label: b.name })),
  ];
  if (historyRef && !refOptions.some((o) => o.value === historyRef)) {
    refOptions.push({ value: historyRef, label: historyRef });
  }

  return (
    <>
      {onHistoryRefChange && (
        <div className="wb-history-ref-row">
          <Select
            value={historyRef}
            onChange={onHistoryRefChange}
            ariaLabel={t("wb.commitLog")}
            align="stretch"
            options={refOptions}
          />
        </div>
      )}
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
            const isSelected = c.sha === selectedSha;
            const isWantedOpen = c.sha === expandedSha;
            const files = isSelected && activeDetail?.sha === c.sha ? activeDetail.files : null;
            const isInitialLoading = isWantedOpen && loadingDetail && !files;
            const isExpanded = isWantedOpen && !!files;
            const drawerId = `wb-commit-files-${c.short_sha}`;
            return (
              <div key={c.sha} className="wb-commit-group">
                <button
                  type="button"
                  className={`wb-commit-card ${isSelected ? "selected" : ""}`}
                  aria-current={isSelected || undefined}
                  aria-expanded={isExpanded}
                  aria-controls={drawerId}
                  onClick={() => onSelectCommit(c.sha)}
                  title={c.subject}
                >
                  <span className="wb-commit-top">
                    {isInitialLoading ? (
                      <span className="wb-commit-chev" aria-hidden="true">
                        <Spinner size={12} />
                      </span>
                    ) : (
                      <motion.span
                        className="wb-commit-chev"
                        aria-hidden="true"
                        initial={false}
                        animate={{ rotate: isExpanded ? 90 : 0 }}
                        transition={move}
                      >
                        <ChevronRightIcon size={13} />
                      </motion.span>
                    )}
                    <span className="wb-commit-subj">{c.subject}</span>
                  </span>
                  <span className="wb-commit-meta">
                    <span className="wb-commit-meta-left mono">
                      {c.short_sha} · {c.author} · {c.relative_date}
                    </span>
                    <span className="wb-commit-files mono">{t("wb.filesCount", { count: c.files_changed })}</span>
                  </span>
                </button>
                <AnimatePresence initial={false}>
                  {isExpanded && (
                    <motion.div
                      key={drawerId}
                      id={drawerId}
                      className="wb-commit-files-motion"
                      variants={reduced ? instantCollapse : collapse}
                      initial="closed"
                      animate="open"
                      exit="closed"
                    >
                      <div className="wb-commit-files-drawer">
                        {files.length === 0 ? (
                          <div className="wb-commit-files-loading">{t("wb.noChanges")}</div>
                        ) : (
                          files.map((f) => {
                            const sel = activeFile?.path === f.path && activeFile?.orig_path === f.orig_path;
                            const displayName = f.path.split("/").pop() ?? f.path;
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
                                  <FileNodeIcon name={displayName} />
                                  <span className="mono">{f.path}</span>
                                </span>
                                <span className={`wb-git-badge ${fileStatusClass(f.status)}`}>{f.status}</span>
                              </button>
                            );
                          })
                        )}
                      </div>
                    </motion.div>
                  )}
                </AnimatePresence>
              </div>
            );
          })
        )}
      </div>
    </>
  );
}

/** Commit summary header (clamped title + expandable body drawer) + full-height per-file diff. */
export function CommitDetailView({
  sessionId,
  root,
  worktreeId,
  detail,
  loadingDetail,
  activeFile,
  onError,
  onToast,
  onExpandSidebar,
}: {
  sessionId: string;
  root: string;
  worktreeId?: string;
  detail: GitShowResponse | null;
  loadingDetail: boolean;
  activeFile: GitCommitFile | null;
  onError: (msg: string) => void;
  onToast: (msg: string) => void;
  /** When set (commit list collapsed), shows the "expand commit list" button before the title. */
  onExpandSidebar?: () => void;
}) {
  const t = useT();
  const reduced = useReducedMotion();
  const move = reduced ? { duration: 0 } : unfold;
  const [fileDiff, setFileDiff] = useState<GitCommitFileDiffResponse | null>(null);
  const [loadingDiff, setLoadingDiff] = useState(false);
  const [viewMode, setViewMode] = useDiffViewMode();
  const [detailsOpen, setDetailsOpen] = useState(false);
  const [titleClamped, setTitleClamped] = useState(false);
  const titleRef = useRef<HTMLHeadingElement>(null);

  // Auto-collapse details drawer whenever the selected commit changes.
  useEffect(() => {
    setDetailsOpen(false);
  }, [detail?.sha]);

  // Measure whether the 2-line clamped commit subject overflows so the toggle button hides on short subjects with no body.
  useLayoutEffect(() => {
    const el = titleRef.current;
    if (!el) {
      setTitleClamped(false);
      return;
    }
    const measure = () => {
      setTitleClamped(el.scrollHeight > el.clientHeight + 1);
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [detail?.sha, detail?.subject]);

  useEffect(() => {
    if (!activeFile || !detail) {
      setFileDiff(null);
      return;
    }
    let cancelled = false;
    setLoadingDiff(true);
    workspaceWorkbench
      .gitCommitFileDiff(sessionId, {
        sha: detail.sha,
        path: activeFile.path,
        orig_path: activeFile.orig_path,
        root: root || undefined,
        worktree: worktreeId,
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
  }, [sessionId, root, worktreeId, detail, activeFile, onError]);

  if (!detail) {
    return <div className="wb-editor-empty">{loadingDetail ? "…" : t("wb.noCommits")}</div>;
  }

  const bodyText = detail.body?.trim() ?? "";
  const hasDetails = bodyText.length > 0 || titleClamped;

  const copySha = () => {
    void navigator.clipboard
      ?.writeText(detail.sha)
      .then(() => onToast(t("wb.copied")))
      .catch(() => undefined);
  };

  const toggleDetails = () => {
    if (!hasDetails) return;
    setDetailsOpen((v) => !v);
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
            <h2
              ref={titleRef}
              className={`wb-commit-title ${hasDetails ? "is-expandable" : ""}`}
              title={hasDetails ? (detailsOpen ? t("wb.collapseCommitDetails") : t("wb.expandCommitDetails")) : detail.subject}
              onClick={toggleDetails}
            >
              {detail.subject}
            </h2>
          </div>
          <div className="wb-commit-head-actions">
            {hasDetails && (
              <button
                type="button"
                className="wb-icon-btn wb-commit-details-btn"
                aria-expanded={detailsOpen}
                aria-label={detailsOpen ? t("wb.collapseCommitDetails") : t("wb.expandCommitDetails")}
                title={detailsOpen ? t("wb.collapseCommitDetails") : t("wb.expandCommitDetails")}
                onClick={toggleDetails}
              >
                <motion.span
                  className="wb-commit-details-chev"
                  aria-hidden="true"
                  initial={false}
                  animate={{ rotate: detailsOpen ? 180 : 0 }}
                  transition={move}
                >
                  <ChevronDown size={15} />
                </motion.span>
              </button>
            )}
            <button type="button" className="wb-btn-outline wb-sha-copy mono" onClick={copySha} title={t("wb.copySha")}>
              <CopyIcon size={13} />
              <span>{detail.short_sha}</span>
            </button>
          </div>
        </div>

        <AnimatePresence initial={false}>
          {detailsOpen && hasDetails && (
            <motion.div
              key={`details-${detail.sha}`}
              className="wb-commit-drawer-motion"
              variants={reduced ? instantCollapse : collapse}
              initial="closed"
              animate="open"
              exit="closed"
            >
              <div className="wb-commit-details-drawer">
                <p className="wb-commit-full-title">{detail.subject}</p>
                {bodyText && <pre className="wb-commit-body">{bodyText}</pre>}
              </div>
            </motion.div>
          )}
        </AnimatePresence>

        <div className="wb-commit-summary-meta">
          <span className="wb-commit-meta-text">
            {detail.author} · {detail.relative_date} · {t("wb.filesChanged", { count: detail.files.length })}
          </span>
          <span className="wb-commit-stat mono">
            <span className="add">+{detail.additions}</span>
            <span className="del">-{detail.deletions}</span>
          </span>
        </div>
      </div>

      {activeFile ? (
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
            <motion.div
              key={`${detail.sha}:${activeFile.path}`}
              className="wb-diff-scroll"
              initial={reduced || paneSliding() ? false : { opacity: 0, y: 6 }}
              animate={{ opacity: 1, y: 0 }}
              transition={reduced ? { duration: 0 } : fadeSlow}
            >
              {fileDiff.hunks.map((hunk) => (
                <div key={hunk.index} className="wb-hunk">
                  <div className="wb-hunk-head">
                    <span className="wb-hunk-hdr mono">{hunk.header}</span>
                  </div>
                  <DiffHunkLines hunk={hunk} viewMode={viewMode} path={activeFile.path} />
                </div>
              ))}
            </motion.div>
          )}
        </div>
      ) : (
        <div className="wb-editor-empty">{t("wb.noChanges")}</div>
      )}
    </div>
  );
}
