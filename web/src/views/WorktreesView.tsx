import { AnimatePresence } from "motion/react";
import { useEffect, useState } from "react";
import { errorText } from "../api";
import { formatBytes, worktrees, WORKTREES_CHANGED, type WorktreeListItem } from "../api/worktrees";
import { BranchIcon, RefreshIcon, Spinner, TrashIcon } from "../brand/Icons";
import { ConfirmModal, ErrorBar } from "../components/common";
import { useToast } from "../components/common/Toast";
import { HeaderActions, SettingsLoading } from "../components/settings/MasterDetail";
import { navigate } from "../hooks/useHashRoute";
import { useResource } from "../hooks/useResource";
import { useT } from "../i18n";

/** Settings → Worktrees (#106): every Oort-managed worktree, disk usage and cleanup. */
export function WorktreesView() {
  const t = useT();
  const toast = useToast();
  const list = useResource(worktrees.list);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [confirm, setConfirm] = useState<WorktreeListItem | null>(null);

  const reload = list.reload;
  useEffect(() => {
    window.addEventListener(WORKTREES_CHANGED, reload);
    return () => window.removeEventListener(WORKTREES_CHANGED, reload);
  }, [reload]);

  const prune = async () => {
    setBusy("prune");
    setError(null);
    try {
      const r = await worktrees.prune();
      toast(t("wt.list.pruned", { repos: r.pruned_repos, orphaned: r.orphaned }));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(null);
    }
  };

  const cleanup = async (w: WorktreeListItem) => {
    setBusy(w.id);
    setError(null);
    try {
      await worktrees.remove(w.id, true);
      toast(t("wt.list.cleaned"));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(null);
    }
  };

  const items = list.data?.worktrees ?? [];
  // Cleaned-up rows stay out of the way: what still takes disk space or needs a decision first.
  const shown = items.filter((w) => w.exists || w.status === "active" || w.status === "orphaned");

  return (
    <div className="wt-settings">
      <HeaderActions>
        <button type="button" className="head-action" onClick={() => void prune()} disabled={busy === "prune"}>
          {busy === "prune" ? <Spinner size={13} /> : <RefreshIcon size={13} />}
          {t("wt.list.prune")}
        </button>
      </HeaderActions>
      <ErrorBar error={error ?? list.error} onDismiss={() => setError(null)} />
      {list.data && (
        <div className="wt-settings-summary">
          <span>{t("wt.list.total", { count: shown.length, size: formatBytes(list.data.total_bytes) })}</span>
          <span className="mono" title={list.data.base_dir}>
            {t("wt.list.baseDir", { dir: list.data.base_dir })}
          </span>
        </div>
      )}
      {!list.data ? (
        !list.error && <SettingsLoading />
      ) : shown.length === 0 ? (
        <div className="wt-settings-empty">
          <BranchIcon size={20} />
          <p>{t("wt.list.empty")}</p>
        </div>
      ) : (
        <ul className="wt-settings-list">
          {shown.map((w) => {
            const inUse = w.status === "active" && w.session_count > 0;
            return (
              <li key={w.id} className={`wt-settings-row ${w.status}`}>
                <div className="wt-settings-main">
                  <div className="wt-settings-title">
                    <BranchIcon size={13} />
                    <span className="mono">{w.branch_name}</span>
                    <span className={`wt-status-chip ${w.status}`}>{t(`wt.status.${w.status}`)}</span>
                    {!w.exists && <span className="wt-status-chip warn">{t("wt.list.missing")}</span>}
                    {w.dirty && <span className="wt-status-chip warn">{t("wt.list.dirty")}</span>}
                  </div>
                  <div className="wt-settings-meta">
                    <span>{w.session_title ?? t("wt.list.deletedSession")}</span>
                    <span className="mono">
                      {w.base_ref} · {w.base_commit_sha.slice(0, 7)}
                    </span>
                    {w.exists && <span className="mono">{formatBytes(w.disk_bytes)}</span>}
                  </div>
                  <div className="wt-settings-path mono" title={w.worktree_path}>
                    {w.worktree_path}
                  </div>
                </div>
                <div className="wt-settings-actions">
                  {w.session_title && (
                    <button type="button" className="btn ghost small" onClick={() => navigate("chat", w.session_id)}>
                      {t("wt.list.openChat")}
                    </button>
                  )}
                  {inUse ? (
                    <span className="wt-settings-inuse">{t("wt.list.inUse")}</span>
                  ) : (
                    <button type="button" className="btn ghost small danger-text" disabled={busy === w.id} onClick={() => setConfirm(w)}>
                      {busy === w.id ? <Spinner size={12} /> : <TrashIcon size={12} />}
                      {t("wt.list.cleanup")}
                    </button>
                  )}
                </div>
              </li>
            );
          })}
        </ul>
      )}
      <AnimatePresence>
        {confirm && (
          <ConfirmModal
            title={t("wt.list.cleanup")}
            body={
              <>
                {t("wt.list.cleanupConfirm", { path: confirm.worktree_path, branch: confirm.branch_name })}
                {confirm.dirty && (
                  <>
                    <br />
                    {t("wt.discardLoses")}
                  </>
                )}
              </>
            }
            confirmLabel={t("wt.list.cleanup")}
            cancelLabel={t("wt.cancel")}
            onConfirm={() => {
              const w = confirm;
              setConfirm(null);
              void cleanup(w);
            }}
            onClose={() => setConfirm(null)}
          />
        )}
      </AnimatePresence>
    </div>
  );
}
