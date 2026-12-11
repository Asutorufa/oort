import { useEffect, useState } from "react";
import { errorText } from "../../api";
import { missionControl, type ChangedFile, type MissionSessionCard, type SessionChanges } from "../../api/missionControl";
import { worktrees } from "../../api/worktrees";
import { useT } from "../../i18n";
import { useAction } from "./MissionCard";

function DiffLines({ diff }: { diff: string }) {
  return (
    <pre className="mc-diff mono">
      {diff.split("\n").map((l, i) => {
        const cls = l.startsWith("+++") || l.startsWith("---") ? "meta" : l.startsWith("+") ? "add" : l.startsWith("-") ? "del" : l.startsWith("@@") ? "hunk" : "";
        return (
          <span key={i} className={cls}>
            {l}
            {"\n"}
          </span>
        );
      })}
    </pre>
  );
}

/** Worktree & Diff: the changed files, one file's diff, and merging the worktree back. */
export function InspectorDiff({ c, onError }: { c: MissionSessionCard; onError: (m: string) => void }) {
  const t = useT();
  const { busy, run } = useAction(onError);
  const [changes, setChanges] = useState<SessionChanges | null>(null);
  const [selected, setSelected] = useState<ChangedFile | null>(null);
  const [diff, setDiff] = useState<{ diff: string; truncated: boolean } | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [reloadKey, setReloadKey] = useState(0);
  const id = c.session_id;
  const stamp = c.diff_summary ? `${c.diff_summary.files}:${c.diff_summary.additions}:${c.diff_summary.deletions}` : "";

  useEffect(() => {
    let live = true;
    missionControl
      .changes(id)
      .then((ch) => {
        if (!live) return;
        setChanges(ch);
        setError(null);
        setSelected((s) => (s ? (ch.files.find((f) => f.path === s.path && f.root === s.root) ?? null) : (ch.files[0] ?? null)));
      })
      .catch((e) => live && setError(errorText(e)));
    return () => {
      live = false;
    };
  }, [id, stamp, reloadKey]);

  useEffect(() => {
    if (!selected) {
      setDiff(null);
      return;
    }
    let live = true;
    missionControl
      .fileDiff(id, selected.path, selected.root)
      .then((d) => live && setDiff(d))
      .catch((e) => live && setError(errorText(e)));
    return () => {
      live = false;
    };
  }, [id, selected]);

  const merge = () =>
    run(async () => {
      const r = await worktrees.merge(id, { mode: "squash", commit_uncommitted: true });
      if (r.merged) setNote(t("mc.drawer.merged", { target: r.worktree?.base_ref ?? c.workspace?.base_branch ?? "" }));
      else if (r.conflicts?.length) setNote(t("mc.drawer.mergeConflicts", { files: r.conflicts.join(", ") }));
      else setNote(r.detail ?? null);
      setReloadKey((k) => k + 1);
    });

  if (error) return <div className="mc-tab-body"><p className="mc-banner danger">{error}</p></div>;
  if (!changes) return <div className="mc-tab-body"><p className="mc-muted">{t("mc.drawer.loading")}</p></div>;
  if (!changes.has_workspace || !changes.is_git_repo) {
    return <div className="mc-tab-body"><p className="mc-muted">{t("mc.drawer.noWorkspace")}</p></div>;
  }

  return (
    <div className="mc-tab-body">
      <div className="mc-card-row mono">
        <span className="mc-meta">
          {changes.branch}
          {changes.base ? ` → ${changes.base}` : ""}
        </span>
        {c.workspace?.kind === "worktree" && (
          <button type="button" className="small primary" disabled={busy || changes.files.length === 0} onClick={merge}>
            {t("mc.drawer.mergeWorktree")}
          </button>
        )}
      </div>
      {note && <p className="mc-banner">{note}</p>}
      {changes.files.length === 0 ? (
        <p className="mc-muted">{t("mc.drawer.noChanges")}</p>
      ) : (
        <ul className="mc-files">
          {changes.files.map((f) => {
            const on = selected?.path === f.path && selected?.root === f.root;
            return (
              <li key={`${f.root ?? ""}:${f.path}`}>
                <button type="button" className={on ? "on" : ""} onClick={() => setSelected(f)}>
                  <span className="mc-file-status mono">{f.untracked ? "U" : f.status}</span>
                  <span className="mc-file-path mono">{f.path}</span>
                  <span className="mc-diffstat mono">
                    {f.insertions != null && <span className="add">+{f.insertions}</span>}{" "}
                    {f.deletions != null && <span className="del">-{f.deletions}</span>}
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
      )}
      {selected && diff ? (
        <>
          <DiffLines diff={diff.diff} />
          {diff.truncated && <p className="mc-muted">{t("mc.drawer.truncated")}</p>}
        </>
      ) : (
        changes.files.length > 0 && <p className="mc-muted">{t("mc.drawer.selectFile")}</p>
      )}
    </div>
  );
}
