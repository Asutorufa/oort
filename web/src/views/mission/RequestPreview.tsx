import { useEffect, useState } from "react";
import { sessions } from "../../api";
import type { PendingRequest } from "../../api/missionControl";
import { useT } from "../../i18n";
import { readableSummary } from "../../lib/missionBoard";
import { diffExcerpt, requestView, type RequestView } from "../../lib/missionFocus";
import { DiffLines } from "./DiffLines";

/** The details (diff, command) of one pending call; the board itself only streams a summary. */
function useRequestView(sessionId: string, requestId: string): RequestView | null {
  const [got, setGot] = useState<{ key: string; view: RequestView | null } | null>(null);
  const key = `${sessionId}:${requestId}`;
  useEffect(() => {
    let live = true;
    sessions
      .getTail(sessionId, 1)
      .then((d) => live && setGot({ key, view: requestView(d.pending_approvals.find((p) => p.call.id === requestId)) }))
      // The summary stays; approving reports its own errors.
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [sessionId, requestId, key]);
  return got?.key === key ? got.view : null;
}

/** What a pending call would do: its diff, its command, or a readable summary of its arguments. */
export function RequestPreview({ sessionId, r, lines }: { sessionId: string; r: PendingRequest; lines: number }) {
  const t = useT();
  const view = useRequestView(sessionId, r.request_id);
  const excerpt = view?.diff ? diffExcerpt(view.diff, lines) : [];
  const pDeny = r.reviewer_verdict?.p_deny;
  const note = pDeny != null ? `P(deny)=${pDeny.toFixed(2)}` : r.sandbox_mode && r.sandbox_mode !== "offline" ? r.sandbox_mode : null;
  return (
    <div className="mc-tool mono">
      <div className="mc-tool-head">
        <span className="mc-tool-name mc-ellipsis" title={r.tool_name}>
          {view?.title ?? r.tool_name}
        </span>
        {r.child_agent && <span className="mc-pill accent mono mc-truncate">{r.child_agent}</span>}
        {view?.created && <span className="mc-tool-note">{t("approval.newFile")}</span>}
        {note && <span className="mc-tool-note">{note}</span>}
      </div>
      {view?.note && <p className="mc-tool-words">{view.note}</p>}
      {excerpt.length > 0 ? (
        <>
          {view?.path && (
            <div className="mc-tool-path mc-ellipsis" title={view.path}>
              {view.path}
            </div>
          )}
          <DiffLines lines={excerpt} className="inline" />
        </>
      ) : (
        <code className={`mc-tool-summary ${view?.error ? "danger" : ""}`} style={{ WebkitLineClamp: lines }}>
          {view?.command ?? view?.error ?? readableSummary(r.summary)}
        </code>
      )}
    </div>
  );
}
