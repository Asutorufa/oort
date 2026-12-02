import { AnimatePresence, motion, type Variants } from "motion/react";
import { useCallback, useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { sessions } from "../../api";
import type { WorkspaceChangesResponse, WorkspaceFileDiff } from "../../api/types";
import { RefreshIcon, XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { useFadeOnChange } from "../../hooks/useFadeOnChange";
import { backdrop, spring } from "../../lib/motion";
import { isImeComposing } from "../../lib/shortcuts";
import { inferCanvasKindFromPath } from "../canvas/model";

const drawer: Variants = {
  hidden: { x: "100%" },
  shown: { x: 0, transition: spring },
  exit: { x: "100%", transition: { duration: 0.18, ease: "easeIn" } },
};

function DiffLines({ diff }: { diff: string }) {
  const lines = diff.split("\n");
  return (
    <pre className="wsc-diff-code">
      {lines.map((line, idx) => {
        let cls = "wsc-diff-line";
        if (line.startsWith("+") && !line.startsWith("+++")) cls += " add";
        else if (line.startsWith("-") && !line.startsWith("---")) cls += " del";
        else if (line.startsWith("@@") || line.startsWith("diff ") || line.startsWith("---") || line.startsWith("+++")) cls += " hunk";
        return (
          <span key={idx} className={cls}>
            {line || " "}
          </span>
        );
      })}
    </pre>
  );
}

/**
 * Header pill + slide-over drawer showing Git status and per-file unified diffs
 * for the current session's `workspace_root`.
 */
export function WorkspaceChangesPill({
  sessionId,
  workspaceRoot,
  refreshKey,
  open: controlledOpen,
  onOpenChange,
  onOpenCanvasFile,
  hideTrigger = false,
  onCountChange,
}: {
  sessionId: string;
  workspaceRoot: string | null;
  refreshKey: number;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  onOpenCanvasFile?: (path: string) => void;
  hideTrigger?: boolean;
  onCountChange?: (count: number) => void;
}) {
  const t = useT();
  const [internalOpen, setInternalOpen] = useState(false);
  const open = controlledOpen ?? internalOpen;
  // Depends on whether the caller controls it, not on the value: an identity that changed on
  // every open would rerun the session reset below and close the panel at once.
  const controlled = controlledOpen !== undefined;
  const setOpen = useCallback(
    (next: boolean) => {
      if (!controlled) setInternalOpen(next);
      onOpenChange?.(next);
    },
    [controlled, onOpenChange],
  );

  const [data, setData] = useState<WorkspaceChangesResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [diff, setDiff] = useState<WorkspaceFileDiff | null>(null);
  const [loadingDiff, setLoadingDiff] = useState(false);

  const loadChanges = useCallback(async () => {
    if (!workspaceRoot) {
      setData(null);
      return;
    }
    setLoading(true);
    try {
      const res = await sessions.changes(sessionId);
      setData(res);
    } catch {
      // ignore transient errors
    } finally {
      setLoading(false);
    }
  }, [sessionId, workspaceRoot]);

  useEffect(() => {
    setOpen(false);
    setSelectedPath(null);
    setDiff(null);
    setData(null);
  }, [sessionId, setOpen]);

  useEffect(() => {
    void loadChanges();
  }, [loadChanges, refreshKey]);

  useEffect(() => {
    if (!open) return;
    void loadChanges();
  }, [open, loadChanges]);

  useEffect(() => {
    if (!open || !data?.files.length) {
      setSelectedPath(null);
      setDiff(null);
      return;
    }
    if (!selectedPath || !data.files.some((f) => f.path === selectedPath)) {
      setSelectedPath(data.files[0].path);
    }
  }, [open, data, selectedPath]);

  useEffect(() => {
    if (!open || !selectedPath) return;
    let active = true;
    setLoadingDiff(true);
    sessions
      .changeDiff(sessionId, selectedPath)
      .then((res) => {
        if (active) setDiff(res);
      })
      .catch(() => {
        if (active) setDiff(null);
      })
      .finally(() => {
        if (active) setLoadingDiff(false);
      });
    return () => {
      active = false;
    };
  }, [open, sessionId, selectedPath]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (isImeComposing(e)) return;
      if (e.key === "Escape") setOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, setOpen]);

  // Title and diff fade in together once another file has loaded, starting from the top.
  const diffPane = useFadeOnChange<HTMLDivElement>(diff?.path);
  useEffect(() => {
    diffPane.current?.scrollTo(0, 0);
  }, [diff?.path, diffPane]);

  const count = workspaceRoot && (!data || data.is_git_repo) ? (data?.files.length ?? 0) : 0;

  useEffect(() => {
    onCountChange?.(count);
  }, [count, onCountChange]);

  if (!workspaceRoot) return null;
  // Hide if we already checked and it is not a git repo
  if (data && !data.is_git_repo) return null;

  return (
    <>
      {!hideTrigger && (
        <button
          type="button"
          className={`btn ghost nowrap ${open ? "on" : ""}`}
          onClick={() => setOpen(true)}
          title={t("obs.changesTitle")}
        >
          <span>{t("obs.changes")}</span>
          {count > 0 && <span className="obs-pill-count">{count}</span>}
        </button>
      )}

      {createPortal(
        <AnimatePresence>
          {open && (
            <motion.div key="changes" className="wsc-backdrop" variants={backdrop} initial="hidden" animate="shown" exit="exit" onClick={() => setOpen(false)}>
              <motion.aside variants={drawer} className="wsc-drawer" role="dialog" aria-label={t("obs.changesTitle")} onClick={(e) => e.stopPropagation()}>
                <header className="wsc-head">
                  <h3>{t("obs.changesTitle")}</h3>
                  {data?.branch && <span className="wsc-branch">{data.branch}</span>}
                  {count > 0 && <span className="obs-pill-count">{count}</span>}
                  <span className="spacer" />
                  <button type="button" className="btn ghost small" disabled={loading} onClick={() => void loadChanges()}>
                    <RefreshIcon size={13} />
                    {t("obs.refresh")}
                  </button>
                  <button type="button" className="btn ghost small" aria-label={t("common.close")} onClick={() => setOpen(false)}>
                    <XIcon size={15} />
                  </button>
                </header>

                {!data?.is_git_repo ? (
                  <div className="wsc-empty">{t("obs.changesNotGit")}</div>
                ) : data.files.length === 0 ? (
                  <div className="wsc-empty">{t("obs.changesEmpty")}</div>
                ) : (
                  <div className="wsc-body">
                    <motion.ul className="wsc-files" layoutScroll>
                      {data.files.map((f) => {
                        const badgeCls = f.untracked ? "U" : f.status;
                        return (
                          <li key={f.path}>
                            <button
                              type="button"
                              className={`wsc-file-btn ${selectedPath === f.path ? "selected" : ""}`}
                              onClick={() => setSelectedPath(f.path)}
                            >
                              {selectedPath === f.path && <motion.span layoutId="wsc-file-active" className="nav-highlight" transition={spring} />}
                              <span className={`wsc-status ${badgeCls}`}>{f.status}</span>
                              <span className="wsc-path" title={f.path}>{f.path}</span>
                              {(f.insertions != null || f.deletions != null) && (
                                <span className="wsc-stats">
                                  {f.insertions ? <span className="wsc-add">+{f.insertions}</span> : null}
                                  {f.deletions ? <span className="wsc-del">-{f.deletions}</span> : null}
                                </span>
                              )}
                            </button>
                          </li>
                        );
                      })}
                    </motion.ul>

                    <div ref={diffPane} className="wsc-diff-pane">
                      {selectedPath ? (
                        <>
                          {/* The previous file stays until the next one has loaded, so nothing flashes. */}
                          <div className="wsc-diff-head-row">
                            <div className="wsc-diff-title">{diff?.path ?? selectedPath}</div>
                            {onOpenCanvasFile && inferCanvasKindFromPath(selectedPath) && (
                              <button
                                type="button"
                                className="btn ghost small"
                                onClick={() => {
                                  setOpen(false);
                                  onOpenCanvasFile(selectedPath);
                                }}
                              >
                                {t("canvas.open")}
                              </button>
                            )}
                          </div>
                          {diff?.diff ? (
                            <>
                              <DiffLines diff={diff.diff} />
                              {diff.truncated && <div className="muted">{t("obs.changesTruncated")}</div>}
                            </>
                          ) : (
                            <div className="wsc-empty">{loadingDiff ? "…" : t("obs.changesNoDiff")}</div>
                          )}
                        </>
                      ) : (
                        <div className="wsc-empty">{t("obs.changesPickFile")}</div>
                      )}
                    </div>
                  </div>
                )}
              </motion.aside>
            </motion.div>
          )}
        </AnimatePresence>,
        document.body,
      )}
    </>
  );
}
