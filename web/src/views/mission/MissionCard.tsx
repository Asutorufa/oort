import { motion, useReducedMotion } from "motion/react";
import type { KeyboardEvent, MouseEvent, ReactNode } from "react";
import { sessions } from "../../api";
import type { MissionSessionCard } from "../../api/missionControl";
import { AlertIcon, SidebarIcon, TerminalIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { formatCost, goalPercent } from "../../lib/missionBoard";
import { isApproval } from "../../lib/missionFocus";
import { PROPOSE_PLAN } from "../../lib/plan";
import { cardMotion, Elapsed, layoutTransition, Progress } from "./motion";
import { Diffstat, Place } from "./Place";
import { RequestPreview } from "./RequestPreview";
import { activityLabel, backendLabel, decide, useAction, type CardActions } from "./shared";

/** Buttons inside a card act on the card's session; only the rest of the card opens the drawer. */
const stop = (e: MouseEvent | KeyboardEvent) => e.stopPropagation();

/**
 * `wide`: the only card of the zone, split in two so it fills the row. `grid`: one of several.
 * `stack`: one column; running sessions shrink to a row (tablets and phones).
 */
export type CardLayout = "wide" | "grid" | "stack";

function StatusPill({ c }: { c: MissionSessionCard }) {
  const t = useT();
  if (c.status === "needs_approval") {
    const asks = c.pending_requests[0] && !isApproval(c.pending_requests[0]);
    return <span className="mc-pill warn mono">{t(asks ? "mc.badge.question" : "mc.badge.approval")}</span>;
  }
  if (c.status === "halted") return <span className="mc-pill danger mono">{t("mc.col.halted")}</span>;
  return (
    <span className="mc-pill accent mono">
      <span className="mc-dot ok" />
      {t("mc.col.running")}
    </span>
  );
}

/** What a running session is doing, with its goal's progress when that is known. */
function ActivityPanel({ c }: { c: MissionSessionCard }) {
  const t = useT();
  const pct = goalPercent(c.goal?.progress);
  const label = activityLabel(t, c);
  const text = [label, c.step && c.step !== label ? c.step : null].filter(Boolean).join(" · ") || t("mc.col.running");
  return (
    <div className="mc-live-panel mono">
      <div className="mc-live-line">
        <span className="mc-dot accent pulse" />
        <span className="mc-ellipsis" title={text}>
          {text}
        </span>
        {pct != null && <span className="mc-live-pct">{pct}%</span>}
      </div>
      {c.goal && (
        <div className="mc-live-sub mc-ellipsis" title={c.goal.summary}>
          {t("mc.goalProgress")} · {c.goal.summary}
        </div>
      )}
      {(c.subagents.total > 0 || c.queued_steers > 0) && (
        <div className="mc-live-sub mc-ellipsis">
          {[
            c.subagents.total > 0 && t("mc.subagents", { total: c.subagents.total, running: c.subagents.running }),
            c.queued_steers > 0 && t("mc.queued", { count: c.queued_steers }),
          ]
            .filter(Boolean)
            .join(" · ")}
        </div>
      )}
      {pct != null && <Progress pct={pct} />}
    </div>
  );
}

/** One session of the upper zone. Clicking anywhere but a button opens the Quick Inspector. */
export function MissionCard({
  c,
  projectName,
  actions,
  layout,
}: {
  c: MissionSessionCard;
  projectName?: string;
  actions: CardActions;
  layout: CardLayout;
}) {
  const t = useT();
  const { busy, run } = useAction(actions.onError);
  const reduced = useReducedMotion();
  const id = c.session_id;
  const cost = formatCost(c.metrics.cost_usd);
  const startedAt = c.metrics.started_at;
  const first = c.pending_requests[0];
  const approval = first && isApproval(first) ? first : undefined;
  const tone = c.status === "needs_approval" ? "warn" : c.status === "halted" ? "danger" : "ok";
  const goal = c.goal?.controllable && (c.goal.status === "active" || c.goal.status === "paused") ? c.goal : undefined;
  const open = () => actions.inspect(id);

  const time = (startedAt != null || cost) && (
    <span className="mc-time mono">
      {startedAt != null && <Elapsed startedAt={startedAt} />}
      {startedAt != null && cost ? " · " : ""}
      {cost}
    </span>
  );
  const stopButton = (
    <button type="button" className="mc-btn outline danger sm" disabled={busy} onClick={() => run(() => sessions.cancel(id))}>
      {t("mc.action.stop")}
    </button>
  );
  const openButton = (
    <button type="button" className="mc-btn outline sm" onClick={() => actions.openChat(id)}>
      {t("mc.action.open")}
    </button>
  );

  let panel: ReactNode = null;
  let left: ReactNode = (
    <button type="button" className="mc-text-btn" onClick={open}>
      <SidebarIcon size={15} />
      {t("mc.action.inspect")}
    </button>
  );
  let right: ReactNode = null;
  if (c.status === "needs_approval") {
    if (approval) {
      panel = <RequestPreview sessionId={id} r={approval} lines={layout === "wide" ? 12 : layout === "grid" ? 6 : 5} />;
      right = (
        <>
          <button type="button" className="mc-btn outline sm" disabled={busy} onClick={() => run(() => decide(id, approval, false))}>
            {t("mc.action.deny")}
          </button>
          <button type="button" className="mc-btn primary sm" disabled={busy} onClick={() => run(() => decide(id, approval, true))}>
            {t("mc.action.approve")}
          </button>
        </>
      );
    } else if (first?.tool_name === PROPOSE_PLAN) {
      panel = (
        <div className="mc-tool">
          <div className="mc-tool-head mono">
            <span className="mc-tool-name mc-ellipsis">{t("plan.title")}</span>
          </div>
          <p className="mc-body">{t("plan.mcReview")}</p>
        </div>
      );
      right = (
        <button type="button" className="mc-btn primary sm" onClick={() => actions.openChat(id)}>
          {t("plan.mcOpen")}
        </button>
      );
    } else if (first) {
      panel = (
        <div className="mc-tool">
          <div className="mc-tool-head mono">
            <span className="mc-tool-name mc-ellipsis">{first.child_agent ?? first.tool_name}</span>
            {first.is_secret && <span className="mc-tool-note">{t("mc.secret")}</span>}
          </div>
          <p className="mc-body">{first.summary || first.reason}</p>
        </div>
      );
      right = (
        <button type="button" className="mc-btn primary sm" onClick={open}>
          {t("mc.action.answerInDrawer")}
        </button>
      );
    }
  } else if (c.status === "halted") {
    panel = c.halt_reason ? (
      <div className="mc-banner danger">
        <AlertIcon size={15} />
        <span>{c.halt_reason}</span>
      </div>
    ) : null;
    right = (
      <>
        {openButton}
        <button type="button" className="mc-btn primary sm" disabled={busy} onClick={() => run(() => sessions.retry(id))}>
          {t("mc.action.resume")}
        </button>
      </>
    );
  } else {
    panel = <ActivityPanel c={c} />;
    left = (
      <button type="button" className="mc-text-btn" onClick={open}>
        <TerminalIcon size={15} />
        {t("mc.action.liveLogs")}
      </button>
    );
    right = (
      <>
        {goal && (
          <button
            type="button"
            className="mc-btn tertiary sm"
            disabled={busy}
            onClick={() => run(() => sessions.controlAcpGoal(id, { action: goal.status === "active" ? "pause" : "resume" }))}
          >
            {t(goal.status === "active" ? "mc.action.pauseGoal" : "mc.action.resumeGoal")}
          </button>
        )}
        {stopButton}
        {openButton}
      </>
    );
  }

  const compact = layout === "stack" && c.status === "running";
  const extra = c.pending_requests.length - 1;
  return (
    <motion.article
      layout="position"
      layoutId={`mc-card-${id}`}
      variants={cardMotion(reduced)}
      initial="hidden"
      animate="shown"
      exit="exit"
      transition={layoutTransition(reduced)}
      className={`mc-card is-${layout} tone-${tone} ${compact ? "is-compact" : ""}`}
      tabIndex={0}
      aria-label={c.title}
      onClick={open}
      onKeyDown={(e) => {
        if (e.target === e.currentTarget && e.key === "Enter") {
          e.preventDefault();
          e.stopPropagation();
          open();
        }
      }}
    >
      {compact ? (
        <>
          <div className="mc-compact-main">
            <div className="mc-compact-title">
              <span className="mc-dot ok" />
              <h3 className="mc-card-title">{c.title || t("mc.untitled")}</h3>
              <span className="mc-pill neutral mono mc-truncate">{backendLabel(t, c)}</span>
            </div>
            <div className="mc-compact-meta mono">
              <Place c={c} projectName={projectName} prefix />
              {activityLabel(t, c) && <span className="mc-ellipsis">{activityLabel(t, c)}</span>}
              {time}
            </div>
          </div>
          <div onClick={stop} onKeyDown={stop}>
            {stopButton}
          </div>
        </>
      ) : (
        <>
          <div className="mc-card-main">
            <div className="mc-card-top">
              <span className="mc-card-badges">
                <StatusPill c={c} />
                <span className="mc-pill neutral mono mc-truncate" title={backendLabel(t, c)}>
                  {backendLabel(t, c)}
                </span>
              </span>
              {time}
            </div>
            <h3 className="mc-card-title">{c.title || t("mc.untitled")}</h3>
            <div className="mc-card-place">
              <Place c={c} projectName={projectName} prefix />
              <Diffstat c={c} />
            </div>
          </div>
          {panel && <div className="mc-card-panel">{panel}</div>}
          <div className="mc-card-foot" onClick={stop} onKeyDown={stop}>
            <span className="mc-card-foot-left">
              {left}
              {extra > 0 && <span className="mc-time mono">{t("mc.moreRequests", { count: extra })}</span>}
            </span>
            <span className="mc-card-foot-right">{right}</span>
          </div>
        </>
      )}
    </motion.article>
  );
}
