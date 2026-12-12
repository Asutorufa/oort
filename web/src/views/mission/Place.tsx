import type { MissionSessionCard } from "../../api/missionControl";
import { placeOf } from "../../lib/missionFocus";

/** `oort · wt: feat/x`; renders nothing when the session has neither a project nor a workspace. */
export function Place({ c, projectName, prefix = false, className = "" }: { c: MissionSessionCard; projectName?: string; prefix?: boolean; className?: string }) {
  const p = placeOf(c, projectName);
  if (!p) return null;
  const place = p.place && (prefix && c.workspace?.kind === "worktree" ? `wt: ${p.place}` : p.place);
  return (
    <span className={`mc-place mono ${className}`} title={[p.project, place].filter(Boolean).join(" · ")}>
      {p.project && <strong>{p.project}</strong>}
      {p.project && place ? " · " : ""}
      {place}
    </span>
  );
}

/** `+142 -18`, when the session's worktree has changes. */
export function Diffstat({ c }: { c: MissionSessionCard }) {
  const d = c.diff_summary;
  if (!d || d.files === 0) return null;
  return (
    <span className="mc-diffstat mono">
      <span className="add">+{d.additions}</span> <span className="del">-{d.deletions}</span>
    </span>
  );
}
