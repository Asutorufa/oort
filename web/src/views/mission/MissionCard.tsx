import { motion, useReducedMotion } from "motion/react";
import { useState } from "react";
import { errorText, sessions } from "../../api";
import type { CardStatus, MissionSessionCard, PendingRequest } from "../../api/missionControl";
import { AlertIcon, PauseIcon } from "../../brand/Icons";
import { useT, type T } from "../../i18n";
import { formatCost, formatElapsed, goalPercent, needsDrawer } from "../../lib/missionBoard";
import { cardMotion, layoutTransition, Progress } from "./motion";

export type DrawerTab = "activity" | "diff" | "usage";

export interface CardActions {
  /** Opens the Quick Inspector on a tab. */
  inspect: (id: string, tab?: DrawerTab) => void;
  openChat: (id: string) => void;
  onError: (message: string) => void;
}

/** `Native · sonnet-4`, `Codex App-Server`, `ACP · Claude Code`. */
export function backendLabel(t: T, c: MissionSessionCard): string {
  if (c.protocol === "codex_app_server") return t("mc.badge.codex");
  if (c.protocol === "acp") return t("mc.badge.acp", { name: c.agent_name ?? "agent" });
  return t("mc.badge.native", { model: c.model });
}

/** `wt: feat/x`, `ssh: host`, `oort · local`. */
export function workspaceLabel(c: MissionSessionCard): string | null {
  const w = c.workspace;
  if (!w) return null;
  if (w.kind === "worktree") return `wt: ${w.branch ?? w.label}`;
  if (w.kind === "ssh") return `ssh: ${w.label}`;
  return `${w.label} · local`;
}

/** What a running card says it is doing. */
export function activityLabel(t: T, c: MissionSessionCard): string | null {
  if (!c.sub_status) return c.step ?? null;
  const known = `mc.sub.${c.sub_status}`;
  const label = t(known as Parameters<T>[0]);
  return label === known ? c.sub_status : label;
}

/** Runs a card action, reporting a failure to the board. */
export function useAction(onError: (m: string) => void) {
  const [busy, setBusy] = useState(false);
  const run = async (f: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await f();
    } catch (e) {
      onError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return { busy, run };
}

export const STATUS_DOT: Record<CardStatus, string> = {
  needs_approval: "warn",
  running: "accent",
  idle: "ok",
  halted: "danger",
};

function RequestBlock({ c, r, actions }: { c: MissionSessionCard; r: PendingRequest; actions: CardActions }) {
  const t = useT();
  const { busy, run } = useAction(actions.onError);
  const verdict = r.reviewer_verdict?.p_deny != null ? `P(deny)=${r.reviewer_verdict.p_deny.toFixed(2)}` : null;
  if (r.kind === "elicitation" || r.is_secret) {
    return (
      <>
        <div className="mc-pills">
          {r.child_agent && <span className="mc-pill accent mono">{r.child_agent}{r.is_secret ? ` · ${t("mc.secret")}` : ""}</span>}
          {!r.child_agent && <span className="mc-pill mono">{r.tool_name}</span>}
          {!r.child_agent && r.is_secret && <span className="mc-pill accent mono">{t("mc.secret")}</span>}
        </div>
        <p className="mc-body">{r.summary || r.reason}</p>
      </>
    );
  }
  return (
    <>
      <div className="mc-request">
        <div className="mc-request-head">
          <span className="mono">{r.tool_name}</span>
          {r.child_agent && <span className="mc-pill accent mono">{r.child_agent}</span>}
          {verdict && <span className="mc-pill accent mono">{verdict}</span>}
          {r.sandbox_mode && r.sandbox_mode !== "offline" && <span className="mc-pill mono">{r.sandbox_mode}</span>}
        </div>
        <code className="mc-request-summary">{r.summary}</code>
      </div>
      {/* Buttons act on the request; only the rest of the card opens the drawer. */}
      <div className="mc-actions" onClick={(e) => e.stopPropagation()} onKeyDown={(e) => e.stopPropagation()}>
        <button
          type="button"
          className="small"
          disabled={busy}
          onClick={() => run(() => sessions.input(c.session_id, { type: "approval", call_id: r.request_id, decision: "deny", reason: "The user declined." }))}
        >
          {t("mc.action.deny")}
        </button>
        <button
          type="button"
          className="small primary"
          disabled={busy}
          onClick={() => run(() => sessions.input(c.session_id, { type: "approval", call_id: r.request_id, decision: "approve" }))}
        >
          {t("mc.action.approve")}
        </button>
      </div>
    </>
  );
}

function GoalBar({ c }: { c: MissionSessionCard }) {
  const t = useT();
  const goal = c.goal;
  if (!goal) return null;
  const pct = goalPercent(goal.progress);
  return (
    <div className="mc-goal">
      <div className="mc-goal-head mono">
        <span className="mc-goal-label" title={goal.summary}>
          {t("mc.goalProgress")}
          {goal.progress && pct == null ? ` · ${goal.progress}` : ""}
        </span>
        {pct != null && <span>{pct}%</span>}
      </div>
      {pct != null && (
        <Progress pct={pct} />
      )}
    </div>
  );
}

/** One session on the board. Clicking anywhere but a button opens the Quick Inspector. */
export function MissionCard({ c, unread, actions }: { c: MissionSessionCard; unread: boolean; actions: CardActions }) {
  const t = useT();
  const { busy, run } = useAction(actions.onError);
  const ws = workspaceLabel(c);
  const cost = formatCost(c.metrics.cost_usd);
  const time = formatElapsed(c.metrics.elapsed_secs);
  const first = c.pending_requests[0];
  const goalActive = c.goal?.status === "active";
  const goalPaused = c.goal?.status === "paused";
  const open = () => actions.inspect(c.session_id);
  const stop = (e: React.MouseEvent | React.KeyboardEvent) => e.stopPropagation();
  const reduced = useReducedMotion();

  return (
    <motion.article
      layout="position"
      layoutId={`mc-card-${c.session_id}`}
      variants={cardMotion(reduced)}
      initial="hidden"
      animate="shown"
      exit="exit"
      transition={layoutTransition(reduced)}
      className={`mc-card is-${c.status}`}
      tabIndex={0}
      role="button"
      aria-label={c.title}
      onClick={open}
      onKeyDown={(e) => {
        if (e.target === e.currentTarget && (e.key === "Enter" || e.key === " ")) {
          e.preventDefault();
          open();
        }
      }}
    >
      <div className="mc-card-top">
        <span className="mc-pill mono">{backendLabel(t, c)}</span>
        {c.status === "idle" && c.sub_status === "process_warm" ? (
          <span className="mc-pill accent mono">{t("mc.sub.process_warm")}</span>
        ) : c.status === "idle" ? (
          unread && <span className="mc-dot ok" title={t("mc.unread")} aria-label={t("mc.unread")} />
        ) : (
          <span className={`mc-meta mono ${c.status === "halted" && cost ? "danger" : ""}`}>
            {c.status === "halted" && cost ? cost : cost ? `${time} · ${cost}` : time}
          </span>
        )}
      </div>
      <h3 className="mc-card-title">{c.title || "—"}</h3>

      {c.status === "needs_approval" && (
        <>
          {ws && <div className="mc-meta mono">{ws}</div>}
          {first && <RequestBlock c={c} r={first} actions={actions} />}
          {c.pending_requests.length > 1 && <div className="mc-meta mono">+{c.pending_requests.length - 1}</div>}
          {needsDrawer(c) && (
            <div className="mc-actions" onClick={stop} onKeyDown={stop}>
              <button type="button" className="small full" onClick={() => actions.inspect(c.session_id, "activity")}>
                {t("mc.action.answerInDrawer")}
              </button>
            </div>
          )}
        </>
      )}

      {c.status === "running" && (
        <>
          <div className="mc-pills">
            {c.sub_status === "goal_continue" && <span className="mc-pill accent mono">GOAL_CONTINUE</span>}
            {c.subagents.total > 0 && (
              <span className="mc-pill mono">{t("mc.subagents", { total: c.subagents.total, running: c.subagents.running })}</span>
            )}
            {c.queued_steers > 0 && <span className="mc-pill mono">{t("mc.queued", { count: c.queued_steers })}</span>}
          </div>
          {c.sub_status !== "goal_continue" && (
            <div className="mc-activity mono">
              <span className="mc-dot accent pulse" />
              <span className="mc-activity-text" title={c.step}>
                {activityLabel(t, c)}
                {c.step && c.sub_status === "running_tool" ? ` · ${c.step}` : ""}
              </span>
            </div>
          )}
          <GoalBar c={c} />
          <div className="mc-card-foot" onClick={stop} onKeyDown={stop}>
            <span className="mc-meta mono">{ws}</span>
            {c.goal?.controllable && (goalActive || goalPaused) ? (
              <button
                type="button"
                className="ghost small"
                disabled={busy}
                onClick={() => run(() => sessions.controlAcpGoal(c.session_id, { action: goalActive ? "pause" : "resume" }))}
              >
                <PauseIcon size={13} />
                {goalActive ? t("mc.action.pauseGoal") : t("mc.action.resumeGoal")}
              </button>
            ) : (
              <button type="button" className="ghost small" disabled={busy} onClick={() => run(() => sessions.cancel(c.session_id))}>
                {t("mc.action.cancel")}
              </button>
            )}
          </div>
        </>
      )}

      {c.status === "idle" && (
        <>
          <div className="mc-card-row mono">
            <span className="mc-meta">{ws}</span>
            {c.diff_summary && c.diff_summary.files > 0 && (
              <span className="mc-diffstat">
                <span className="add">+{c.diff_summary.additions}</span> <span className="del">-{c.diff_summary.deletions}</span>
              </span>
            )}
          </div>
          <div className="mc-actions" onClick={stop} onKeyDown={stop}>
            {c.process_alive ? (
              <>
                <button type="button" className="small" disabled={busy} onClick={() => run(() => sessions.disconnectAcp(c.session_id))}>
                  {t("mc.action.stopAcp")}
                </button>
                <button type="button" className="ghost small" onClick={() => actions.openChat(c.session_id)}>
                  {t("mc.action.open")}
                </button>
              </>
            ) : c.workspace?.kind === "worktree" && c.diff_summary && c.diff_summary.files > 0 ? (
              <>
                <button type="button" className="small" onClick={() => actions.inspect(c.session_id, "diff")}>
                  {t("mc.action.diff")}
                </button>
                <button type="button" className="small secondary" onClick={() => actions.inspect(c.session_id, "diff")}>
                  {t("mc.action.merge")}
                </button>
              </>
            ) : (
              <button type="button" className="ghost small" onClick={() => actions.openChat(c.session_id)}>
                {t("mc.action.open")}
              </button>
            )}
          </div>
        </>
      )}

      {c.status === "halted" && (
        <>
          <div className="mc-banner danger">
            <AlertIcon size={14} />
            <span>{c.halt_reason}</span>
          </div>
          <div className="mc-actions" onClick={stop} onKeyDown={stop}>
            <button type="button" className="small" onClick={() => actions.inspect(c.session_id)}>
              {t("mc.action.inspect")}
            </button>
            <button type="button" className="small primary" disabled={busy} onClick={() => run(() => sessions.retry(c.session_id))}>
              {t("mc.action.resume")}
            </button>
          </div>
        </>
      )}
    </motion.article>
  );
}
