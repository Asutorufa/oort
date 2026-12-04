import { AnimatePresence, motion, type Variants } from "motion/react";
import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { sessions } from "../../api";
import type { WorkspaceChangesResponse, WorkspaceFileDiff, WorktreeBinding } from "../../api/types";
import { worktrees, WORKTREES_CHANGED, type WorktreeStatus } from "../../api/worktrees";
import { BranchIcon, RefreshIcon, ServerIcon, XIcon } from "../../brand/Icons";
import { useFadeOnChange } from "../../hooks/useFadeOnChange";
import { useT } from "../../i18n";
import { backdrop, spring } from "../../lib/motion";
import { isImeComposing } from "../../lib/shortcuts";
import { highlightDiffLines, languageFor, type HastNode } from "../attachments/codeLines";
import { inferCanvasKindFromPath } from "../canvas/model";
import { WorktreeFooter } from "./WorktreeFooter";

const drawer: Variants = {
  hidden: { x: "100%" },
  shown: { x: 0, transition: spring },
  exit: { x: "100%", transition: { duration: 0.18, ease: "easeIn" } },
};

type HighlightFn = (source: string, language: string) => HastNode[] | null;

let highlightCache: HighlightFn | null = null;
let highlightPromise: Promise<HighlightFn> | null = null;
function loadHighlight(): Promise<HighlightFn> {
  if (highlightCache) return Promise.resolve(highlightCache);
  if (!highlightPromise) {
    highlightPromise = import("../attachments/highlight").then((m) => {
      highlightCache = m.highlight;
      return m.highlight;
    });
  }
  return highlightPromise;
}

const renderHast = (node: HastNode, key: number): ReactNode =>
  node.type === "text" ? (
    node.value
  ) : (
    <span key={key} className={node.properties?.className?.join(" ")}>
      {node.children.map(renderHast)}
    </span>
  );

function DiffLines({ diff, path }: { diff: string; path: string }) {
  const language = languageFor(path);
  const [highlighter, setHighlighter] = useState<HighlightFn | null>(() => highlightCache);

  useEffect(() => {
    if (!language || highlighter) return;
    let active = true;
    void loadHighlight().then(
      (fn) => {
        if (active) setHighlighter(() => fn);
      },
      () => {},
    );
    return () => {
      active = false;
    };
  }, [language, highlighter]);

  const lines = useMemo(
    () => highlightDiffLines(diff, language, highlighter),
    [diff, language, highlighter],
  );

  return (
    <pre className="wsc-diff-code">
      <code className="wsc-diff-lines">
        {lines.map((line, idx) => {
          const cls =
            line.kind === "add" || line.kind === "del" || line.kind === "hunk"
              ? `wsc-diff-line ${line.kind}`
              : "wsc-diff-line";
          return (
            <span key={idx} className={cls}>
              {line.prefix && <span className="wsc-diff-sig">{line.prefix}</span>}
              {line.tokens && line.tokens.length > 0
                ? line.tokens.map(renderHast)
                : line.text || (line.prefix ? "" : " ")}
            </span>
          );
        })}
      </code>
    </pre>
  );
}

/** `Local` / `SSH · host` next to a root's alias (#100). */
function RootLocation({ host, readOnly, path }: { host?: string | null; readOnly?: boolean; path?: string }) {
  const t = useT();
  if (!host) return <span className="ssh-badge local">{t("ssh.root.local")}</span>;
  return (
    <span className={`ssh-badge ${readOnly ? "warn" : ""}`} title={path ? `ssh://${host}${path}` : undefined}>
      <ServerIcon size={11} />
      {t("ssh.root.badge", { host })}
    </span>
  );
}

interface SelectedFile {
  /** Key used for active selection (`<root>/<path>` when multi-root, or `<path>`). */
  key: string;
  /** Relative path inside `root` (or workspace). */
  path: string;
  root?: string | null;
}

/**
 * Header pill + slide-over drawer showing Git status and per-file unified diffs
 * for the current session's workspace (single-root or multi-root Project #62).
 */
export function WorkspaceChangesPill({
  sessionId,
  workspaceRoot,
  hasProject = false,
  refreshKey,
  open: controlledOpen,
  onOpenChange,
  onOpenCanvasFile,
  hideTrigger = false,
  onCountChange,
  worktree = null,
  busySession = false,
  onWorktreeChanged,
}: {
  sessionId: string;
  workspaceRoot: string | null;
  hasProject?: boolean;
  /** The session's isolated Git worktree (#106). */
  worktree?: WorktreeBinding | null;
  /** The session is mid-turn (merge and discard wait). */
  busySession?: boolean;
  /** The worktree was merged, discarded or cleaned up. */
  onWorktreeChanged?: () => void;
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
  const controlled = controlledOpen !== undefined;
  const setOpen = useCallback(
    (next: boolean) => {
      if (!controlled) setInternalOpen(next);
      onOpenChange?.(next);
    },
    [controlled, onOpenChange],
  );

  const enabled = !!workspaceRoot || hasProject;
  const [data, setData] = useState<WorkspaceChangesResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [selected, setSelected] = useState<SelectedFile | null>(null);
  const [diff, setDiff] = useState<WorkspaceFileDiff | null>(null);
  const [loadingDiff, setLoadingDiff] = useState(false);

  const [wtStatus, setWtStatus] = useState<WorktreeStatus | null>(null);
  const worktreeId = worktree?.id ?? null;

  const loadChanges = useCallback(async () => {
    if (!enabled) {
      setData(null);
      return;
    }
    setLoading(true);
    try {
      const [res, wt] = await Promise.all([
        sessions.changes(sessionId),
        worktreeId ? worktrees.status(sessionId).then((r) => r.worktree, () => null) : Promise.resolve(null),
      ]);
      setData(res);
      setWtStatus(wt);
    } catch {
      // ignore transient errors
    } finally {
      setLoading(false);
    }
  }, [sessionId, enabled, worktreeId]);

  useEffect(() => {
    const onChanged = () => void loadChanges();
    window.addEventListener(WORKTREES_CHANGED, onChanged);
    return () => window.removeEventListener(WORKTREES_CHANGED, onChanged);
  }, [loadChanges]);

  useEffect(() => {
    setOpen(false);
    setSelected(null);
    setDiff(null);
    setData(null);
    setWtStatus(null);
  }, [sessionId, setOpen]);

  useEffect(() => {
    void loadChanges();
  }, [loadChanges, refreshKey]);

  useEffect(() => {
    if (!open) return;
    void loadChanges();
  }, [open, loadChanges]);

  const isMultiRoot = (data?.roots?.length ?? 0) > 1;

  useEffect(() => {
    if (!open || !data?.files.length) {
      setSelected(null);
      setDiff(null);
      return;
    }
    if (isMultiRoot && data.roots) {
      const all: SelectedFile[] = [];
      for (const r of data.roots) {
        for (const f of r.files) {
          all.push({ key: `${r.alias}/${f.path}`, path: f.path, root: r.alias });
        }
      }
      if (!selected || !all.some((x) => x.key === selected.key)) {
        setSelected(all[0] ?? null);
      }
    } else if (!selected || !data.files.some((f) => f.path === selected.key)) {
      const first = data.files[0];
      setSelected({ key: first.path, path: first.path, root: first.root ?? null });
    }
  }, [open, data, selected, isMultiRoot]);

  useEffect(() => {
    if (!open || !selected) return;
    let active = true;
    setLoadingDiff(true);
    sessions
      .changeDiff(sessionId, selected.path, selected.root)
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
  }, [open, sessionId, selected]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (isImeComposing(e)) return;
      if (e.key === "Escape") setOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, setOpen]);

  const diffPane = useFadeOnChange<HTMLDivElement>(diff ? `${diff.root ?? ""}:${diff.path}` : null);
  useEffect(() => {
    diffPane.current?.scrollTo(0, 0);
  }, [diff?.path, diff?.root, diffPane]);

  const count = enabled && (!data || data.is_git_repo) ? (data?.files.length ?? 0) : 0;
  const totals = (data?.files ?? []).reduce(
    (acc, f) => ({ ins: acc.ins + (f.insertions ?? 0), del: acc.del + (f.deletions ?? 0) }),
    { ins: 0, del: 0 },
  );
  const gitRepoCount = data?.roots ? data.roots.filter((r) => r.is_git_repo).length : 0;

  useEffect(() => {
    onCountChange?.(count);
  }, [count, onCountChange]);

  if (!enabled) return null;
  if (data && !data.is_git_repo && !isMultiRoot) return null;

  return (
    <>
      {!hideTrigger && (
        <button
          type="button"
          className={`btn ghost nowrap ${open ? "on" : ""}`}
          onClick={() => setOpen(true)}
          title={data?.ssh_host ? `${t("obs.changesTitle")} · ${t("ssh.root.badge", { host: data.ssh_host })}` : t("obs.changesTitle")}
        >
          {data?.ssh_host && <ServerIcon size={12} />}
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
                  {isMultiRoot ? (
                    <span className="wsc-multi-summary">
                      {t("projects.changesSummary", { files: count, repos: gitRepoCount })}
                    </span>
                  ) : (
                    <>
                      {data?.ssh_host && <RootLocation host={data.ssh_host} />}
                      {data?.branch && !wtStatus && <span className="wsc-branch">{data.branch}</span>}
                      {count > 0 && <span className="obs-pill-count">{count}</span>}
                      {data?.base && <span className="wt-vs-base mono">{t("wt.vsBase", { sha: data.base })}</span>}
                    </>
                  )}
                  <span className="spacer" />
                  <button type="button" className="btn ghost small" disabled={loading} onClick={() => void loadChanges()}>
                    <RefreshIcon size={13} />
                    {t("obs.refresh")}
                  </button>
                  <button type="button" className="btn ghost small" aria-label={t("common.close")} onClick={() => setOpen(false)}>
                    <XIcon size={15} />
                  </button>
                </header>
                {wtStatus && (
                  <div className="wt-strip">
                    <span className="wt-strip-branch mono">
                      <BranchIcon size={12} />
                      {t("wt.strip", { branch: wtStatus.branch_name, base: wtStatus.base_ref })}
                    </span>
                    <span className="wt-strip-stats mono">
                      {[
                        wtStatus.ahead > 0 ? t("wt.aheadShort", { count: wtStatus.ahead }) : null,
                        totals.ins || totals.del ? `+${totals.ins} −${totals.del}` : null,
                      ]
                        .filter(Boolean)
                        .join(" · ")}
                    </span>
                  </div>
                )}

                {!data?.is_git_repo && !isMultiRoot ? (
                  <div className="wsc-empty">{t("obs.changesNotGit")}</div>
                ) : !isMultiRoot && data && data.files.length === 0 ? (
                  <div className="wsc-empty">{t("obs.changesEmpty")}</div>
                ) : (
                  <div className="wsc-body">
                    {isMultiRoot && data?.roots ? (
                      <div className="wsc-root-groups">
                        {data.roots.map((root) => {
                          const isClean = root.files.length === 0;
                          if (isClean) {
                            return (
                              <section key={root.alias} className="wsc-root-card clean">
                                <div className="wsc-root-title">
                                  <span className="wsc-root-alias">{root.alias}</span>
                                  <RootLocation host={root.ssh_host} readOnly={root.read_only} path={root.path} />
                                  {root.is_primary && <span className="proj-badge primary">{t("projects.rootPrimary")}</span>}
                                  {root.read_only && <span className="proj-badge ro">{t("projects.rootReadOnly")}</span>}
                                </div>
                                <span className="wsc-root-clean-text">
                                  {!root.is_git_repo
                                    ? root.read_only
                                      ? t("projects.changesCleanProtected")
                                      : t("projects.notGit")
                                    : root.read_only
                                      ? t("projects.changesCleanProtected")
                                      : t("projects.changesClean")}
                                </span>
                              </section>
                            );
                          }
                          return (
                            <section key={root.alias} className="wsc-root-card">
                              <div className="wsc-root-head">
                                <div className="wsc-root-title">
                                  <span className="wsc-root-alias">{root.alias}</span>
                                  <RootLocation host={root.ssh_host} readOnly={root.read_only} path={root.path} />
                                  {root.is_primary && <span className="proj-badge primary">{t("projects.rootPrimary")}</span>}
                                  {root.read_only && <span className="proj-badge ro">{t("projects.rootReadOnly")}</span>}
                                </div>
                                <span className="wsc-root-meta">
                                  {[
                                    root.branch,
                                    root.insertions || root.deletions ? `+${root.insertions} -${root.deletions}` : null,
                                  ]
                                    .filter(Boolean)
                                    .join(" · ")}
                                </span>
                              </div>
                              <ul className="wsc-root-files">
                                {root.files.map((f) => {
                                  const key = `${root.alias}/${f.path}`;
                                  const badgeCls = f.untracked ? "U" : f.status;
                                  const active = selected?.key === key;
                                  return (
                                    <li key={key}>
                                      <button
                                        type="button"
                                        className={`wsc-file-btn ${active ? "selected" : ""}`}
                                        onClick={() => setSelected({ key, path: f.path, root: root.alias })}
                                      >
                                        {active && <motion.span layoutId="wsc-file-active" className="nav-highlight" transition={spring} />}
                                        <span className={`wsc-status ${badgeCls}`}>{f.status}</span>
                                        <span className="wsc-path" title={key}>{f.path}</span>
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
                              </ul>
                            </section>
                          );
                        })}
                      </div>
                    ) : (
                      <motion.ul className="wsc-files" layoutScroll>
                        {(data?.files ?? []).map((f) => {
                          const badgeCls = f.untracked ? "U" : f.status;
                          const active = selected?.key === f.path;
                          return (
                            <li key={f.path}>
                              <button
                                type="button"
                                className={`wsc-file-btn ${active ? "selected" : ""}`}
                                onClick={() => setSelected({ key: f.path, path: f.path, root: f.root ?? null })}
                              >
                                {active && <motion.span layoutId="wsc-file-active" className="nav-highlight" transition={spring} />}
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
                    )}

                    <div ref={diffPane} className="wsc-diff-pane">
                      {selected ? (
                        <>
                          <div className="wsc-diff-head-row">
                            <div className="wsc-diff-title">
                              {diff?.root ? `${diff.root}/${diff.path}` : (diff?.path ?? selected.key)}
                            </div>
                            {onOpenCanvasFile && inferCanvasKindFromPath(selected.path) && (
                              <button
                                type="button"
                                className="btn ghost small"
                                onClick={() => {
                                  setOpen(false);
                                  onOpenCanvasFile(selected.key);
                                }}
                              >
                                {t("canvas.open")}
                              </button>
                            )}
                          </div>
                          {diff?.diff ? (
                            <>
                              <DiffLines diff={diff.diff} path={diff.path || selected.path} />
                              {diff.truncated && <div className="muted">{t("obs.changesTruncated")}</div>}
                            </>
                          ) : (
                            <div className="wsc-empty">{loadingDiff ? "…" : t("obs.changesNoDiff")}</div>
                          )}
                        </>
                      ) : (
                        <div className="wsc-empty">{t("obs.changesEmpty")}</div>
                      )}
                    </div>
                  </div>
                )}
                {wtStatus && wtStatus.status === "active" && (
                  <WorktreeFooter
                    sessionId={sessionId}
                    status={wtStatus}
                    busySession={busySession}
                    onChanged={(cleanedUp) => {
                      if (cleanedUp) setWtStatus(null);
                      void loadChanges();
                      onWorktreeChanged?.();
                    }}
                  />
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
