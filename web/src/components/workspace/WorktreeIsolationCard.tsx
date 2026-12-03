import { AnimatePresence, motion } from "motion/react";
import { useEffect, useState } from "react";
import { worktrees, type RepoProbe } from "../../api/worktrees";
import { BranchIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { Select, Switch } from "../ui";

/** What the new-chat screen knows about the folder that would be isolated. */
export interface IsolationTarget {
  /** Local path of the folder (single folder, or a Project's primary local root). */
  path: string;
  /** Project root alias (`""` for a single folder). */
  alias: string;
  /** The folder is on an SSH host (not supported yet). */
  remote: boolean;
}

/** Probes `path` (debounced) and reports whether it can be isolated. */
export function useRepoProbe(path: string | null, remote: boolean): RepoProbe | null {
  const [probe, setProbe] = useState<RepoProbe | null>(null);
  useEffect(() => {
    setProbe(null);
    const p = path?.trim();
    if (!p || remote) return;
    let alive = true;
    const timer = window.setTimeout(() => {
      worktrees.probe(p).then(
        (r) => alive && setProbe(r),
        () => alive && setProbe(null),
      );
    }, 300);
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, [path, remote]);
  return probe;
}

/**
 * "Isolate in Git worktree" (#106): a toggle, the base branch, and a preview of the session
 * branch and worktree directory. Only shown for folders inside a Git repository.
 */
export function WorktreeIsolationCard({
  target,
  probe,
  enabled,
  onEnabled,
  baseRef,
  onBaseRef,
}: {
  target: IsolationTarget;
  probe: RepoProbe | null;
  enabled: boolean;
  onEnabled: (v: boolean) => void;
  baseRef: string;
  onBaseRef: (v: string) => void;
}) {
  const t = useT();
  if (target.remote || !probe?.is_git_repo || !probe.repo) return null;
  const repo = probe.repo;
  const usable = probe.is_toplevel;
  const on = enabled && usable;
  const branches = repo.branches;
  const base = baseRef && branches.some((b) => b.name === baseRef) ? baseRef : (repo.current_branch ?? branches[0]?.name ?? "HEAD");

  return (
    <section className={`wt-card ${on ? "on" : ""}`} aria-label={t("wt.isolate")}>
      <div className="wt-card-head">
        <span className="wt-card-icon">
          <BranchIcon size={16} />
        </span>
        <div className="wt-card-text">
          <span className="wt-card-title">
            {t("wt.isolate")}
            {target.alias && <span className="wt-card-alias">{t("wt.isolatesRoot", { alias: target.alias })}</span>}
          </span>
          <span className="wt-card-desc">{t("wt.isolateDesc")}</span>
        </div>
        <Switch checked={on} onChange={onEnabled} disabled={!usable} ariaLabel={t("wt.isolate")} />
      </div>
      <AnimatePresence initial={false} mode="wait">
        {!usable ? (
          <motion.div key="top" className="wt-card-note" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}>
            {t("wt.notToplevel", { path: repo.toplevel })}
          </motion.div>
        ) : on ? (
          <motion.div
            key="details"
            className="wt-card-grid"
            initial={{ opacity: 0, height: 0 }}
            animate={{ opacity: 1, height: "auto" }}
            exit={{ opacity: 0, height: 0 }}
          >
            <label className="wt-field">
              <span className="wt-field-label">{t("wt.baseBranch")}</span>
              <Select
                className="wt-select"
                ariaLabel={t("wt.baseBranch")}
                value={base}
                onChange={onBaseRef}
                options={
                  branches.length > 0
                    ? branches.map((b) => ({ value: b.name, label: `${b.name} (${b.sha})` }))
                    : [{ value: "HEAD", label: `HEAD${repo.head ? ` (${repo.head})` : ""}` }]
                }
              />
            </label>
            <div className="wt-field">
              <span className="wt-field-label">{t("wt.sessionBranch")}</span>
              <div className="wt-field-value accent">oort/session-…</div>
            </div>
            <div className="wt-field">
              <span className="wt-field-label">{t("wt.directory")}</span>
              <div className="wt-field-value" title={probe.worktree_dir}>
                {probe.worktree_dir ? `…/${probe.worktree_dir.split("/").filter(Boolean).slice(-2).join("/")}/…` : "~/.oort/worktrees/…"}
              </div>
            </div>
          </motion.div>
        ) : (
          <motion.div key="off" className="wt-card-note" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}>
            {t("wt.sharedNote", { path: repo.toplevel })}
          </motion.div>
        )}
      </AnimatePresence>
    </section>
  );
}

/** `worktree: oort/…` next to the composer's tools while isolation is on. */
export function WorktreeComposerPill({ label }: { label: string }) {
  return (
    <span className="wt-composer-pill" title={label}>
      <BranchIcon size={12} />
      <span>{label}</span>
    </span>
  );
}
