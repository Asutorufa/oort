import { useState } from "react";
import { approvalRules, suggestRuleFromTarget } from "../../api/approvalRules";
import { errorText } from "../../api/client";
import type { ConnState, LogEntry } from "../../hooks/useSessionStream";
import { useT } from "../../i18n";
import { Collapse } from "../ui";

const clock = new Intl.DateTimeFormat("en-GB", { hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23" });

interface ApprovalEvaluatedPayload {
  event?: string;
  tool_name?: string;
  target?: string;
  decision?: string;
  source?: string;
  reason?: string;
  latency_ms?: number;
}

function asPromotableReview(entry: LogEntry): ApprovalEvaluatedPayload | null {
  if (entry.type !== "approval_evaluated" || !entry.data || typeof entry.data !== "object") return null;
  const d = entry.data as ApprovalEvaluatedPayload;
  if (d.decision === "allow" && (d.source === "reviewer" || d.source === "reviewer_cache") && d.tool_name) {
    return d;
  }
  return null;
}

function Line({ entry, workspaceRoot }: { entry: LogEntry; workspaceRoot?: string | null }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [promoted, setPromoted] = useState(false);
  const [promoting, setPromoting] = useState(false);
  const [promoteError, setPromoteError] = useState<string | null>(null);
  const expandable = entry.data !== undefined || entry.text !== "";
  const promotable = asPromotableReview(entry);

  const promote = async () => {
    if (!promotable?.tool_name) return;
    setPromoting(true);
    setPromoteError(null);
    try {
      const { matchType, pattern } = suggestRuleFromTarget(promotable.tool_name, promotable.target ?? "");
      await approvalRules.create({
        scope: workspaceRoot ? "workspace" : "global",
        workspace_root: workspaceRoot || undefined,
        tool_name: promotable.tool_name,
        match_type: matchType,
        pattern,
        action: "allow",
        note: promotable.reason ? `Promoted from reviewer: ${promotable.reason}` : "Promoted from reviewer",
      });
      setPromoted(true);
    } catch (e) {
      setPromoteError(errorText(e));
    } finally {
      setPromoting(false);
    }
  };

  return (
    <li>
      <button type="button" className="insp-log-row" aria-expanded={open} disabled={!expandable} onClick={() => setOpen(!open)}>
        <span className="insp-log-seq">{entry.seq ?? "·"}</span>
        <span className="insp-log-time">{clock.format(entry.at)}</span>
        <span className={`insp-log-type ${entry.error ? "error" : ""}`}>{entry.type}</span>
        <span className="insp-log-text">{entry.text}</span>
      </button>
      <Collapse open={open}>
        {promotable && (
          <div className="insp-promote-bar">
            <button type="button" className="btn ghost" disabled={promoting || promoted} onClick={() => void promote()}>
              {promoted
                ? t("approval.promoted")
                : workspaceRoot
                  ? t("approval.promoteWorkspace")
                  : t("approval.promoteGlobal")}
            </button>
            {promoteError && <span className="error-text">{promoteError}</span>}
          </div>
        )}
        <pre className="insp-payload insp-detail">{entry.data === undefined ? entry.text : JSON.stringify(entry.data, null, 2)}</pre>
      </Collapse>
    </li>
  );
}

/** Events received over SSE since the chat was opened, newest first. */
export function LogTab({ log, conn, workspaceRoot }: { log: LogEntry[]; conn: ConnState; workspaceRoot?: string | null }) {
  const t = useT();
  return (
    <ol className="insp-scroll insp-log">
      {conn !== "open" && <li className="insp-empty">{conn === "reconnecting" ? t("status.reconnecting") : t("status.connecting")}</li>}
      {conn === "open" && log.length === 0 && <li className="insp-empty">{t("debug.noEvents")}</li>}
      {log
        .slice(-80)
        .reverse()
        .map((e) => (
          <Line key={e.id} entry={e} workspaceRoot={workspaceRoot} />
        ))}
    </ol>
  );
}
