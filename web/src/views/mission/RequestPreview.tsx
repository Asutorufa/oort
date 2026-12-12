import { useEffect, useState } from "react";
import { sessions } from "../../api";
import type { PendingRequest } from "../../api/missionControl";
import type { ApprovalPreview } from "../../api/types";
import { useT } from "../../i18n";
import { readableSummary } from "../../lib/missionBoard";
import { diffExcerpt } from "../../lib/missionFocus";
import { DiffLines } from "./DiffLines";

/** The server's preview (diff, command) of one pending call; the board itself only streams a summary. */
function usePreview(sessionId: string, requestId: string): ApprovalPreview | null {
  const [got, setGot] = useState<{ key: string; preview: ApprovalPreview | null } | null>(null);
  const key = `${sessionId}:${requestId}`;
  useEffect(() => {
    let live = true;
    sessions
      .getTail(sessionId, 1)
      .then((d) => live && setGot({ key, preview: d.pending_approvals.find((p) => p.call.id === requestId)?.preview ?? null }))
      // The summary stays; approving reports its own errors.
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [sessionId, requestId, key]);
  return got?.key === key ? got.preview : null;
}

/** What a pending call would do: its diff, its command, or a readable summary of its arguments. */
export function RequestPreview({ sessionId, r, lines }: { sessionId: string; r: PendingRequest; lines: number }) {
  const t = useT();
  const preview = usePreview(sessionId, r.request_id);
  const diff = preview?.kind === "diff" && preview.diff ? preview : null;
  const excerpt = diff ? diffExcerpt(diff.diff, lines) : [];
  const pDeny = r.reviewer_verdict?.p_deny;
  const note = pDeny != null ? `P(deny)=${pDeny.toFixed(2)}` : r.sandbox_mode && r.sandbox_mode !== "offline" ? r.sandbox_mode : null;
  return (
    <div className="mc-tool mono">
      <div className="mc-tool-head">
        <span className="mc-tool-name mc-ellipsis">{r.tool_name}</span>
        {r.child_agent && <span className="mc-pill accent mono mc-truncate">{r.child_agent}</span>}
        {diff?.created && <span className="mc-tool-note">{t("approval.newFile")}</span>}
        {note && <span className="mc-tool-note">{note}</span>}
      </div>
      {excerpt.length > 0 && diff ? (
        <>
          <div className="mc-tool-path mc-ellipsis" title={diff.path}>
            {diff.path}
          </div>
          <DiffLines lines={excerpt} className="inline" />
        </>
      ) : (
        <code className={`mc-tool-summary ${preview?.kind === "error" ? "danger" : ""}`} style={{ WebkitLineClamp: lines }}>
          {preview?.kind === "command" ? preview.command : preview?.kind === "error" ? preview.error : readableSummary(r.summary)}
        </code>
      )}
    </div>
  );
}
