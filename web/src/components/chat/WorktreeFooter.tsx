import { AnimatePresence, motion } from "motion/react";
import { useState } from "react";
import { errorText, sessions } from "../../api";
import { MERGE_MODES, worktrees, type MergeMode, type MergeResult, type WorktreeStatus } from "../../api/worktrees";
import { Spinner, TrashIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { useToast } from "../common/Toast";
import { Checkbox, SegmentedControl } from "../ui";

/** Sent to the agent by "Open PR": model-facing, so not translated. */
const PR_PROMPT = (branch: string, base: string) =>
  `Push the branch \`${branch}\` to the remote and open a pull request against \`${base}\` ` +
  "(use the `gh` CLI if it is available). Describe the changes in the pull request body, then reply with its URL.";

const RESOLVE_PROMPT = (branch: string, base: string, files: string[]) =>
  `Merging \`${branch}\` into \`${base}\` stopped on conflicts in: ${files.map((f) => `\`${f}\``).join(", ")}. ` +
  `Merge \`${base}\` into \`${branch}\` in this worktree, resolve the conflicts, run the relevant checks and commit.`;

/**
 * Worktree lifecycle footer of the Git changes drawer (#106): its name and where the branch
 * stands, then Merge / Squash into the base branch, Open PR (handed to the agent) and Discard.
 */
export function WorktreeFooter({
  sessionId,
  status,
  busySession,
  onChanged,
}: {
  sessionId: string;
  status: WorktreeStatus;
  /** The session is mid-turn: merge and discard wait for it. */
  busySession: boolean;
  /** The worktree was merged, discarded or committed to. */
  onChanged: (cleanedUp: boolean) => void;
}) {
  const t = useT();
  const toast = useToast();
  const [panel, setPanel] = useState<"none" | "merge" | "discard">("none");
  const [mode, setMode] = useState<MergeMode>("squash");
  const [message, setMessage] = useState("");
  const [commitFirst, setCommitFirst] = useState(true);
  const [cleanup, setCleanup] = useState(true);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<MergeResult | null>(null);
  const [error, setError] = useState<string | null>(null);

  const dirty = status.dirty_files.length;
  const base = status.base_ref;
  const branch = status.branch_name;
  const short = status.worktree_path.split("/").slice(-2).join("/");

  const merge = async () => {
    setBusy(true);
    setError(null);
    setResult(null);
    try {
      const r = await worktrees.merge(sessionId, {
        mode,
        commit_message: message.trim() || undefined,
        commit_uncommitted: dirty > 0 && commitFirst,
        cleanup_after: cleanup,
      });
      setResult(r);
      if (r.merged) {
        toast(t("wt.merged", { base, commit: r.commit ?? "" }));
        setPanel("none");
        onChanged(r.cleaned_up);
      }
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const discard = async () => {
    setBusy(true);
    setError(null);
    try {
      await worktrees.discard(sessionId, { force: true });
      toast(t("wt.discarded"));
      setPanel("none");
      onChanged(true);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const ask = async (text: string, done?: string) => {
    try {
      await sessions.input(sessionId, { type: "steer", text });
      if (done) toast(done);
    } catch (e) {
      setError(errorText(e));
    }
  };

  const counts = [status.ahead > 0 ? `↑${status.ahead}` : "", status.behind > 0 ? `↓${status.behind}` : ""].filter(Boolean).join(" ");
  // In full only in the tooltip: the list above has the changes, the arrows the rest.
  const state = [
    dirty ? t("wt.dirty", { count: dirty }) : t("wt.clean"),
    status.ahead > 0 ? t("wt.ahead", { count: status.ahead, base }) : null,
    status.behind > 0 ? t("wt.behind", { count: status.behind }) : null,
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <footer className="wt-foot">
      <div className="wt-foot-row" title={`${status.worktree_path}\n${status.exists ? state : t("wt.gone")}`}>
        <span className="wt-foot-path">{short}</span>
        {status.exists ? counts && <span className="wt-foot-counts">{counts}</span> : <span className="wt-foot-gone">{t("wt.gone")}</span>}
      </div>

      <AnimatePresence initial={false}>
        {panel === "merge" && (
          <motion.div key="merge" className="wt-foot-panel" initial={{ opacity: 0, height: 0 }} animate={{ opacity: 1, height: "auto" }} exit={{ opacity: 0, height: 0 }}>
            <SegmentedControl
              ariaLabel={t("wt.mergeMode")}
              value={mode}
              onChange={setMode}
              size="sm"
              full
              options={MERGE_MODES.map((m) => ({ value: m, label: t(`wt.mode.${m}`) }))}
            />
            {(mode === "squash" || mode === "merge" || dirty > 0) && (
              <input
                className="wt-foot-input"
                value={message}
                onChange={(e) => setMessage(e.target.value)}
                placeholder={t("wt.commitMessage")}
                aria-label={t("wt.commitMessage")}
              />
            )}
            {dirty > 0 && <Checkbox checked={commitFirst} onChange={setCommitFirst} label={t("wt.commitUncommitted")} />}
            <Checkbox checked={cleanup} onChange={setCleanup} label={t("wt.cleanupAfter")} />
            <div className="wt-foot-actions">
              <button type="button" className="btn ghost small" onClick={() => setPanel("none")} disabled={busy}>
                {t("wt.cancel")}
              </button>
              <button type="button" className="btn primary small" onClick={() => void merge()} disabled={busy || busySession}>
                {busy ? <Spinner size={12} /> : null}
                {t("wt.merge")}
              </button>
            </div>
          </motion.div>
        )}
        {panel === "discard" && (
          <motion.div key="discard" className="wt-foot-panel danger" role="alertdialog" initial={{ opacity: 0, height: 0 }} animate={{ opacity: 1, height: "auto" }} exit={{ opacity: 0, height: 0 }}>
            <span className="wt-foot-warn">{t("wt.discardConfirm", { branch })}</span>
            {(dirty > 0 || status.ahead > 0) && <span className="wt-foot-sub">{t("wt.discardLoses")}</span>}
            <div className="wt-foot-actions">
              <button type="button" className="btn ghost small" onClick={() => setPanel("none")} disabled={busy}>
                {t("wt.cancel")}
              </button>
              <button type="button" className="btn danger small" onClick={() => void discard()} disabled={busy || busySession}>
                {busy ? <Spinner size={12} /> : null}
                {t("wt.confirm")}
              </button>
            </div>
          </motion.div>
        )}
      </AnimatePresence>

      {result && !result.merged && (
        <div className="wt-foot-conflict" role="alert">
          <span>{t("wt.conflicts", { count: result.conflicts?.length ?? 0 })}</span>
          {result.conflicts && result.conflicts.length > 0 && (
            <ul className="mono">
              {result.conflicts.map((f) => (
                <li key={f}>{f}</li>
              ))}
            </ul>
          )}
          {!result.conflicts?.length && result.detail && <pre className="mono">{result.detail}</pre>}
          {result.conflicts && result.conflicts.length > 0 && (
            <button type="button" className="btn ghost small" onClick={() => void ask(RESOLVE_PROMPT(branch, base, result.conflicts ?? []))}>
              {t("wt.askAgentResolve")}
            </button>
          )}
        </div>
      )}
      {error && (
        <div className="wt-foot-error" role="alert">
          {error}
        </div>
      )}

      {panel === "none" && (
        <div className="wt-foot-buttons">
          <button
            type="button"
            className="wb-bar-btn wt-merge-btn"
            title={t("wt.mergeTo", { base })}
            disabled={!status.exists || busySession || (status.ahead === 0 && dirty === 0)}
            onClick={() => {
              setResult(null);
              setError(null);
              setPanel("merge");
            }}
          >
            <span>{t("wt.mergeTo", { base })}</span>
          </button>
          <button type="button" className="wb-bar-btn" disabled={busySession} onClick={() => void ask(PR_PROMPT(branch, base), t("wt.prSent"))}>
            {t("wt.openPr")}
          </button>
          <button
            type="button"
            className="wb-bar-btn wb-bar-icon wt-discard-btn"
            title={t("wt.discard")}
            aria-label={t("wt.discard")}
            disabled={busySession}
            onClick={() => {
              setError(null);
              setPanel("discard");
            }}
          >
            <TrashIcon size={14} />
          </button>
        </div>
      )}
    </footer>
  );
}
