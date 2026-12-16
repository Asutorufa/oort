import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  workspaceWorkbench,
  type GitDiffResponse,
  type GitStatusResponse,
  type WorkbenchRootInfo,
} from "../../../api/workspaceWorkbench";
import { errorText } from "../../../api";
import { useT } from "../../../i18n";
import { DownloadIcon, MoreIcon, UploadIcon } from "../../../brand/Icons";
import { collapse, instantCollapse } from "../../../lib/motion";
import { FileExplorerTree } from "./FileExplorerTree";
import { formatSelectionRef } from "./diffUtils";
import { ChevIcon, CtxIcon, FileNodeIcon } from "./treeIcons";
import { loadShowHidden, saveShowHidden } from "./workbenchPrefs";

type ChangeKind = "staged" | "unstaged" | "untracked";

interface ChangedRow {
  path: string;
  status: string;
  kind: ChangeKind;
}

interface MobileFilesViewProps {
  sessionId: string;
  roots: WorkbenchRootInfo[];
  activeRoot: string;
  worktreeId?: string;
  forceReadOnly?: boolean;
  activePath: string | null;
  refreshKey: number;
  /** Bumped by the header "Quick open" button to reveal and scroll to the full tree. */
  browseSeq: number;
  onOpenFile: (root: string, path: string) => void;
  onQuoteToChat: (text: string) => void;
  onChanged: () => void;
  onError: (msg: string) => void;
  onToast: (msg: string) => void;
}

const PREVIEW_LINES = 6;

/** Mobile "Files" sheet (Stitch #166 mobile): remote actions, changed-file list, preview card, full tree. */
export function MobileFilesView({
  sessionId,
  roots,
  activeRoot,
  worktreeId,
  forceReadOnly = false,
  activePath,
  refreshKey,
  browseSeq,
  onOpenFile,
  onQuoteToChat,
  onChanged,
  onError,
  onToast,
}: MobileFilesViewProps) {
  const t = useT();
  const reduced = useReducedMotion();
  const sectionCollapse = reduced ? instantCollapse : collapse;
  const [status, setStatus] = useState<GitStatusResponse | null>(null);
  const [selected, setSelected] = useState<ChangedRow | null>(null);
  const [preview, setPreview] = useState<GitDiffResponse | null>(null);
  const [filter, setFilter] = useState("");
  const [rootExpanded, setRootExpanded] = useState(true);
  const [showHidden, setShowHidden] = useState(loadShowHidden);
  const [showAll, setShowAll] = useState(false);
  const [busy, setBusy] = useState(false);
  const uploadRef = useRef<HTMLInputElement>(null);
  const allFilesRef = useRef<HTMLDivElement>(null);

  useEffect(() => saveShowHidden(showHidden), [showHidden]);

  const root = roots.find((r) => r.alias === activeRoot) ?? roots[0];
  const rootArg = activeRoot || undefined;

  const loadStatus = useCallback(async () => {
    try {
      setStatus(await workspaceWorkbench.gitStatus(sessionId, rootArg, worktreeId));
    } catch (e) {
      onError(errorText(e));
    }
  }, [sessionId, rootArg, worktreeId, onError]);

  useEffect(() => {
    void loadStatus();
  }, [loadStatus, refreshKey]);

  const rows: ChangedRow[] = status?.is_git_repo
    ? [
        ...status.staged.map((e) => ({ path: e.path, status: e.status, kind: "staged" as const })),
        ...status.unstaged.map((e) => ({ path: e.path, status: e.status, kind: "unstaged" as const })),
        ...status.untracked.map((e) => ({ path: e.path, status: e.status, kind: "untracked" as const })),
      ]
    : [];

  // Show the full tree when there is nothing to list.
  useEffect(() => {
    if (status && rows.length === 0) setShowAll(true);
  }, [status, rows.length]);

  useEffect(() => {
    if (browseSeq === 0) return;
    setShowAll(true);
    requestAnimationFrame(() => allFilesRef.current?.scrollIntoView({ behavior: "smooth", block: "start" }));
  }, [browseSeq]);

  useEffect(() => {
    if (!selected) {
      setPreview(null);
      return;
    }
    let cancelled = false;
    workspaceWorkbench
      .gitDiff(sessionId, { root: rootArg, path: selected.path, staged: selected.kind === "staged" })
      .then((res) => {
        if (!cancelled) setPreview(res);
      })
      .catch((e) => {
        if (!cancelled) onError(errorText(e));
      });
    return () => {
      cancelled = true;
    };
  }, [sessionId, rootArg, selected, onError]);

  const statusLabel = (kind: ChangeKind) =>
    kind === "staged" ? t("wb.statusStaged") : kind === "unstaged" ? t("wb.statusUnstaged") : t("wb.statusUntracked");

  const hunk = preview?.hunks[0];
  const changedLines = hunk ? hunk.lines.filter((l) => l.kind !== "context").slice(0, PREVIEW_LINES) : [];
  const rangeStart = changedLines.map((l) => l.new_line ?? l.old_line ?? 0).find((n) => n > 0) ?? 0;
  const rangeEnd = [...changedLines].reverse().map((l) => l.new_line ?? l.old_line ?? 0).find((n) => n > 0) ?? rangeStart;
  const snippet = changedLines.map((l) => `${l.kind === "add" ? "+" : "-"} ${l.text}`).join("\n");

  const toggleStage = async () => {
    if (!selected) return;
    setBusy(true);
    try {
      if (selected.kind === "staged") {
        await workspaceWorkbench.gitUnstage(sessionId, { root: rootArg, worktree: worktreeId, paths: [selected.path] });
        setSelected({ ...selected, kind: "unstaged" });
      } else {
        await workspaceWorkbench.gitStage(sessionId, { root: rootArg, worktree: worktreeId, paths: [selected.path] });
        setSelected({ ...selected, kind: "staged" });
      }
      await loadStatus();
      onChanged();
    } catch (e) {
      onError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const quote = () => {
    if (!selected) return;
    if (!snippet || rangeStart === 0) {
      onQuoteToChat(rootArg ? `@${rootArg}/${selected.path}` : `@${selected.path}`);
    } else {
      const ref = formatSelectionRef(selected.path, rangeStart, rangeEnd, rootArg);
      onQuoteToChat(`${ref}\n\`\`\`diff\n${snippet}\n\`\`\``);
    }
    onToast(t("wb.quoteToChat"));
  };

  const handleUpload = (file: File) => {
    if (!root) return;
    const dir = selected?.path.includes("/") ? selected.path.slice(0, selected.path.lastIndexOf("/")) : "";
    const reader = new FileReader();
    reader.onload = async () => {
      const raw = typeof reader.result === "string" ? reader.result : "";
      const b64 = raw.includes(",") ? raw.split(",")[1] : raw;
      try {
        await workspaceWorkbench.uploadFile(sessionId, {
          root: root.alias || undefined,
          worktree: worktreeId,
          path: dir ? `${dir}/${file.name}` : file.name,
          content_base64: b64,
        });
        onChanged();
        await loadStatus();
      } catch (e) {
        onError(errorText(e));
      }
    };
    reader.readAsDataURL(file);
  };

  const downloadPath = selected?.path ?? activePath;
  const readOnly = !!root?.read_only || forceReadOnly;
  const needle = filter.trim().toLowerCase();
  const visibleRows = needle ? rows.filter((r) => r.path.toLowerCase().includes(needle)) : rows;

  return (
    <div className="wb-mfiles">
      <div className="wb-mfiles-top">
        <div className="wb-search-box wb-mfiles-search">
          <span className="wb-search-ico"><CtxIcon kind="search" /></span>
          <input
            type="text"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            placeholder={t("wb.filterFiles")}
            aria-label={t("wb.filterFiles")}
          />
          <span className="wb-mfiles-host mono">
            {root?.ssh_host ? `ssh://${root.ssh_host}` : (root?.label ?? "")}
          </span>
        </div>
        <div className="wb-mfiles-actions">
          <div className="wb-mfiles-btns">
            {!readOnly && (
              <>
                <button type="button" className="wb-btn-outline" onClick={() => uploadRef.current?.click()}>
                  <UploadIcon size={13} />
                  <span>{t("wb.upload")}</span>
                </button>
                <input
                  ref={uploadRef}
                  type="file"
                  hidden
                  onChange={(e) => {
                    const f = e.target.files?.[0];
                    if (f) handleUpload(f);
                    e.target.value = "";
                  }}
                />
              </>
            )}
            {downloadPath ? (
              <a
                className="wb-btn-outline"
                href={workspaceWorkbench.downloadUrl(sessionId, downloadPath, rootArg, worktreeId)}
                download
              >
                <DownloadIcon size={13} />
                <span>{t("wb.download")}</span>
              </a>
            ) : (
              <button type="button" className="wb-btn-outline" disabled>
                <DownloadIcon size={13} />
                <span>{t("wb.download")}</span>
              </button>
            )}
          </div>
          <button
            type="button"
            className={`wb-icon-btn ${showHidden ? "" : "active"}`}
            title={t("wb.hideHidden")}
            aria-label={t("wb.hideHidden")}
            aria-pressed={!showHidden}
            onClick={() => setShowHidden((v) => !v)}
          >
            <CtxIcon kind={showHidden ? "eye" : "eyeOff"} />
          </button>
        </div>
      </div>

      {visibleRows.length > 0 && (
        <div className="wb-mfiles-tree-block">
          <button
            type="button"
            className="wb-root-row"
            aria-expanded={rootExpanded}
            onClick={() => setRootExpanded((v) => !v)}
          >
            <span className="wb-root-left">
              <span className="wb-tree-chev">
                <ChevIcon open={rootExpanded} />
              </span>
              <span className="wb-root-dot" aria-hidden="true" />
              <span className="wb-root-label">{root?.label ?? t("wb.title")}</span>
            </span>
            <span className="wb-root-meta mono">{t("wb.filesChanged", { count: visibleRows.length })}</span>
          </button>
          <AnimatePresence initial={false}>
            {rootExpanded && (
              <motion.div
                key="mfiles-guide"
                className="wb-mfiles-guide"
                variants={sectionCollapse}
                initial="closed"
                animate="open"
                exit="closed"
                style={{ overflow: "hidden" }}
              >
                {visibleRows.map((row) => {
                  const isSel = selected?.path === row.path && selected.kind === row.kind;
                  return (
                    <button
                      key={`${row.kind}:${row.path}`}
                      type="button"
                      className={`wb-mfiles-row ${isSel ? "selected" : ""}`}
                      onClick={() => setSelected(isSel ? null : row)}
                    >
                      <span className="wb-mfiles-row-left">
                        <FileNodeIcon name={row.path} />
                        <span className="wb-mfiles-row-main">
                          <span className="wb-mfiles-path mono">{row.path}</span>
                          <span className="wb-mfiles-sub">{statusLabel(row.kind)}</span>
                        </span>
                      </span>
                      <span className="wb-tree-meta">
                        <span
                          className={`wb-git-badge st-${row.status.toLowerCase()} ${row.kind === "staged" ? "is-staged" : ""}`}
                        >
                          {row.status}
                        </span>
                        {isSel && (
                          <span className="wb-mfiles-more" aria-hidden="true">
                            <MoreIcon size={15} />
                          </span>
                        )}
                      </span>
                    </button>
                  );
                })}
              </motion.div>
            )}
          </AnimatePresence>
        </div>
      )}

      <AnimatePresence initial={false}>
        {selected && (
          <motion.section
            key="mfiles-preview"
            className="wb-mfiles-preview"
            variants={sectionCollapse}
            initial="closed"
            animate="open"
            exit="closed"
            style={{ overflow: "hidden" }}
          >
            <div className="wb-mfiles-preview-head">
              <button
                type="button"
                className="wb-mfiles-open mono"
                title={t("wb.openInEditor")}
                onClick={() => onOpenFile(activeRoot, selected.path)}
              >
                {selected.path.split("/").pop()}
                {rangeStart > 0 ? ` · L${rangeStart}${rangeEnd !== rangeStart ? `–L${rangeEnd}` : ""}` : ""}
              </button>
              <span className="wb-mfiles-preview-tag mono">{statusLabel(selected.kind)}</span>
            </div>
            <pre className="wb-mfiles-snippet mono">{snippet || t("wb.noHunkPreview")}</pre>
            <div className="wb-mfiles-preview-btns">
              {!status?.read_only && (
                <button type="button" className="wb-btn-outline" disabled={busy} onClick={() => void toggleStage()}>
                  {selected.kind === "staged" ? t("wb.unstageFile") : t("wb.stageFile")}
                </button>
              )}
              <button type="button" className="wb-btn-primary" onClick={quote}>
                {t("wb.quoteToChat")}
              </button>
            </div>
          </motion.section>
        )}
      </AnimatePresence>

      <div ref={allFilesRef} className="wb-mfiles-all">
        <button type="button" className="wb-mfiles-all-head" onClick={() => setShowAll((v) => !v)}>
          <ChevIcon open={showAll} />
          <span>{t("wb.allFiles")}</span>
        </button>
        <AnimatePresence initial={false}>
          {showAll && (
            <motion.div
              key="mfiles-all-tree"
              className="wb-mfiles-tree"
              variants={sectionCollapse}
              initial="closed"
              animate="open"
              exit="closed"
              style={{ overflow: "hidden" }}
            >
              <FileExplorerTree
                sessionId={sessionId}
                roots={roots}
                activeRoot={activeRoot}
                worktreeId={worktreeId}
                forceReadOnly={forceReadOnly}
                activePath={activePath}
                refreshKey={refreshKey}
                onSelectFile={onOpenFile}
                onQuotePath={(r, p) => onQuoteToChat(r ? `@${r}/${p}` : `@${p}`)}
                onChanged={onChanged}
                onError={onError}
              />
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    </div>
  );
}
