import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import type { MissionSessionCard } from "../../api/missionControl";
import { useT } from "../../i18n";
import { formatCost, readableSummary, sortCards } from "../../lib/missionBoard";
import { Elapsed, layoutTransition } from "./motion";
import { activityLabel, backendLabel, STATUS_DOT, workspaceLabel, type CardActions } from "./MissionCard";

const ORDER = { needs_approval: 0, running: 1, halted: 2, idle: 3 } as const;

/** Compact list: one dense row per session, the ones that need attention first. */
export function MissionList({ cards, unread, actions }: { cards: MissionSessionCard[]; unread: Set<string>; actions: CardActions }) {
  const t = useT();
  const reduced = useReducedMotion();
  const rows = sortCards(cards).sort((a, b) => ORDER[a.status] - ORDER[b.status]);
  return (
    <div className="mc-list" role="table" aria-label={t("mc.title")}>
      <div className="mc-list-row head" role="row">
        <span role="columnheader">{t("mc.list.session")}</span>
        <span role="columnheader">{t("mc.list.status")}</span>
        <span role="columnheader" className="hide-sm">{t("mc.list.backend")}</span>
        <span role="columnheader" className="hide-sm">{t("mc.list.workspace")}</span>
        <span role="columnheader">{t("mc.list.activity")}</span>
        <span role="columnheader" className="hide-sm num">{t("mc.list.changes")}</span>
        <span role="columnheader" className="num">{t("mc.list.cost")}</span>
        <span role="columnheader" className="num hide-sm">{t("mc.list.time")}</span>
      </div>
      <AnimatePresence initial={false}>
        {rows.map((c) => {
          const req = c.pending_requests[0];
          const activity =
            c.status === "needs_approval" && req
              ? `${req.child_agent ? `${req.child_agent} · ` : ""}${req.tool_name}: ${readableSummary(req.summary)}`
              : c.status === "halted"
                ? c.halt_reason
                : activityLabel(t, c);
          return (
            // Rows slide to their new place when a session changes status.
            <motion.div
              key={c.session_id}
              layout="position"
              initial={reduced ? false : { opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0, transition: { duration: 0.12 } }}
              transition={layoutTransition(reduced)}
              className={`mc-list-row is-${c.status}`}
              role="row"
              tabIndex={0}
              onClick={() => actions.inspect(c.session_id)}
              onKeyDown={(e) => {
                if (e.key === "Enter") actions.inspect(c.session_id);
              }}
            >
              <span role="cell" className="mc-list-title">
                {unread.has(c.session_id) && <span className="mc-dot ok" aria-label={t("mc.unread")} />}
                <span className="ellipsis">{c.title || "—"}</span>
              </span>
              <span role="cell" className="mc-list-status">
                <span className={`mc-dot ${STATUS_DOT[c.status]}`} />
                <span className="ellipsis">{t(`mc.col.${c.status}`)}</span>
              </span>
              <span role="cell" className="mono ellipsis hide-sm">{backendLabel(t, c)}</span>
              <span role="cell" className="mono ellipsis hide-sm">{workspaceLabel(c) ?? "—"}</span>
              <span role="cell" className="mono ellipsis mc-list-activity" title={activity ?? undefined}>{activity ?? "—"}</span>
              <span role="cell" className="mono num hide-sm">
                {c.diff_summary && c.diff_summary.files > 0 ? (
                  <span className="mc-diffstat">
                    <span className="add">+{c.diff_summary.additions}</span> <span className="del">-{c.diff_summary.deletions}</span>
                  </span>
                ) : (
                  "—"
                )}
              </span>
              <span role="cell" className="mono num">{formatCost(c.metrics.cost_usd) ?? "—"}</span>
              <span role="cell" className="mono num hide-sm">{c.metrics.started_at == null ? "—" : <Elapsed startedAt={c.metrics.started_at} />}</span>
            </motion.div>
          );
        })}
      </AnimatePresence>
    </div>
  );
}
