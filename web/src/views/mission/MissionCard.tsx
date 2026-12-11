import { motion, useReducedMotion } from "motion/react";
import { useState } from "react";
import { errorText, sessions } from "../../api";
import type { CardStatus, MissionSessionCard, PendingRequest } from "../../api/missionControl";
import { AlertIcon } from "../../brand/Icons";
import { useT, type T } from "../../i18n";
import { formatCost, goalPercent, readableSummary } from "../../lib/missionBoard";
import { cardMotion, Elapsed, layoutTransition, Progress } from "./motion";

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


/** Buttons inside a card act on the card's session; only the rest of the card opens the drawer. */
const stop = (e: React.MouseEvent | React.KeyboardEvent) => e.stopPropagation();

/** The `project · local` / `wt: branch` row, with the diffstat on the right when there is one. */
function MetaRow({ c }: { c: MissionSessionCard }) {
  const d = c.diff_summary;
  return (
    <div className="mc-meta-row mono">
      <span className="mc-ellipsis">{workspaceLabel(c) ?? "—"}</span>
      {d && d.files > 0 && (
        <span className="mc-diffstat">
          <span className="add">+{d.additions}</span> <span className="del">-{d.deletions}</span>
        </span>
      )}
    </div>
  );
}

function RequestBlock({ c, r, actions }: { c: MissionSessionCard; r: PendingRequest; actions: CardActions }) {
  const t = useT();
  const { busy, run } = useAction(actions.onError);
  if (r.kind === "elicitation" || r.is_secret) {
    return (
      <>
        <div className="mc-pills">
          {r.child_agent ? (
            <span className="mc-pill accent mono">
              {r.child_agent}
              {r.is_secret ? ` · ${t("mc.secret")}` : ""}
            </span>
          ) : (
            <>
              <span className="mc-pill neutral mono">{r.tool_name}</span>
              {r.is_secret && <span className="mc-pill accent mono">{t("mc.secret")}</span>}
            </>
          )}
        </div>
        {(r.summary || r.reason) && <p className="mc-body">{r.summary || r.reason}</p>}
        <div className="mc-actions" onClick={stop} onKeyDown={stop}>
          <button type="button" className="mc-btn secondary sm grow" onClick={() => actions.inspect(c.session_id, "activity")}>
            {t("mc.action.answerInDrawer")}
          </button>
        </div>
      </>
    );
  }
  const verdict = r.reviewer_verdict?.p_deny != null ? `P(deny)=${r.reviewer_verdict.p_deny.toFixed(2)}` : null;
  const state = verdict ?? (r.sandbox_mode && r.sandbox_mode !== "offline" ? r.sandbox_mode : null);
  return (
    <>
      <div className="mc-tool">
        <div className="mc-tool-head">
          <span className="mc-tool-name mono">{r.tool_name}</span>
          {state && <span className={`mc-pill mono ${verdict ? "accent" : "neutral"}`}>{state}</span>}
        </div>
        {r.child_agent && <span className="mc-pill accent mono mc-tool-child">{r.child_agent}</span>}
        <code className="mc-tool-summary mono">{readableSummary(r.summary)}</code>
      </div>
      <div className="mc-actions" onClick={stop} onKeyDown={stop}>
        <button
          type="button"
          className="mc-btn outline sm grow"
          disabled={busy}
          onClick={() => run(() => sessions.input(c.session_id, { type: "approval", call_id: r.request_id, decision: "deny", reason: "The user declined." }))}
        >
          {t("mc.action.deny")}
        </button>
        <button
          type="button"
          className="mc-btn primary sm grow"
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
        <span className="mc-ellipsis" title={goal.summary}>
          {t("mc.goalProgress")}
          {goal.progress && pct == null ? ` · ${goal.progress}` : ""}
        </span>
        {pct != null && <span>{pct}%</span>}
      </div>
      {pct != null && <Progress pct={pct} />}
    </div>
  );
}

/** One session on the board. Clicking anywhere but a button opens the Quick Inspector. */
export function MissionCard({
  c,
  unread,
  actions,
  animateLayout = true,
}: {
  c: MissionSessionCard;
  unread: boolean;
  actions: CardActions;
  /** Off in long columns, where measuring every card on each change would cost too much. */
  animateLayout?: boolean;
}) {
  const t = useT();
  const { busy, run } = useAction(actions.onError);
  const reduced = useReducedMotion();
  const cost = formatCost(c.metrics.cost_usd);
  const startedAt = c.metrics.started_at;
  const first = c.pending_requests[0];
  const goalActive = c.goal?.status === "active";
  const goalPaused = c.goal?.status === "paused";
  const open = () => actions.inspect(c.session_id);
  // An approval waiting on a yes/no is outlined in the warning color; questions keep the default.
  const tone =
    c.status === "needs_approval" ? (first && first.kind === "approval" && !first.is_secret ? "warn" : "default") : c.status === "halted" ? "danger" : c.status === "idle" ? "subtle" : "default";

  return (
    <motion.article
      layout={animateLayout ? "position" : false}
      layoutId={animateLayout ? `mc-card-${c.session_id}` : undefined}
      variants={cardMotion(reduced)}
      initial="hidden"
      animate="shown"
      exit="exit"
      transition={layoutTransition(reduced)}
      className={`mc-card is-${c.status} tone-${tone}`}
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
        <span className="mc-pill neutral mono">{backendLabel(t, c)}</span>
        {c.status === "idle" ? (
          c.sub_status === "process_warm" ? (
            <span className="mc-pill accent mono">{t("mc.sub.process_warm")}</span>
          ) : (
            unread && <span className="mc-dot lg ok" title={t("mc.unread")} aria-label={t("mc.unread")} />
          )
        ) : c.status === "halted" ? (
          cost && <span className="mc-time mono danger">{cost}</span>
        ) : (
          <span className="mc-time mono">
            {startedAt != null && <Elapsed startedAt={startedAt} />}
            {startedAt != null && cost ? " · " : ""}
            {cost}
          </span>
        )}
      </div>
      <h3 className="mc-card-title">{c.title || "—"}</h3>

      {c.status === "needs_approval" && (
        <>
          <MetaRow c={c} />
          {first && <RequestBlock c={c} r={first} actions={actions} />}
          {c.pending_requests.length > 1 && <div className="mc-meta-row mono">+{c.pending_requests.length - 1}</div>}
        </>
      )}

      {c.status === "running" && (
        <>
          {(c.sub_status === "goal_continue" || c.subagents.total > 0 || c.queued_steers > 0) && (
            <div className="mc-pills">
              {c.sub_status === "goal_continue" && <span className="mc-pill accent mono">GOAL_CONTINUE</span>}
              {c.subagents.total > 0 && (
                <span className="mc-pill neutral mono">{t("mc.subagents", { total: c.subagents.total, running: c.subagents.running })}</span>
              )}
              {c.queued_steers > 0 && <span className="mc-pill neutral mono">{t("mc.queued", { count: c.queued_steers })}</span>}
            </div>
          )}
          {c.sub_status !== "goal_continue" && (
            <div className="mc-activity mono">
              <span className="mc-dot accent pulse" />
              <span className="mc-ellipsis" title={c.step}>
                {activityLabel(t, c)}
                {c.step && c.sub_status === "running_tool" ? ` · ${c.step}` : ""}
              </span>
            </div>
          )}
          <GoalBar c={c} />
          <div className="mc-card-foot" onClick={stop} onKeyDown={stop}>
            <span className="mc-meta-row mono mc-ellipsis">{workspaceLabel(c) ?? "—"}</span>
            {c.goal?.controllable && (goalActive || goalPaused) ? (
              <button
                type="button"
                className="mc-btn tertiary xs"
                disabled={busy}
                onClick={() => run(() => sessions.controlAcpGoal(c.session_id, { action: goalActive ? "pause" : "resume" }))}
              >
                {goalActive ? t("mc.action.pauseGoal") : t("mc.action.resumeGoal")}
              </button>
            ) : (
              <button type="button" className="mc-btn tertiary xs" disabled={busy} onClick={() => run(() => sessions.cancel(c.session_id))}>
                {t("mc.action.cancel")}
              </button>
            )}
          </div>
        </>
      )}

      {c.status === "idle" && (
        <>
          <MetaRow c={c} />
          <div className="mc-actions" onClick={stop} onKeyDown={stop}>
            {c.process_alive ? (
              <>
                <button type="button" className="mc-btn outline sm grow" disabled={busy} onClick={() => run(() => sessions.disconnectAcp(c.session_id))}>
                  {t("mc.action.stopAcp")}
                </button>
                <button type="button" className="mc-btn tertiary sm grow" onClick={() => actions.openChat(c.session_id)}>
                  {t("mc.action.open")}
                </button>
              </>
            ) : c.workspace?.kind === "worktree" && c.diff_summary && c.diff_summary.files > 0 ? (
              <>
                <button type="button" className="mc-btn outline sm grow" onClick={() => actions.inspect(c.session_id, "diff")}>
                  {t("mc.action.diff")}
                </button>
                <button type="button" className="mc-btn secondary sm grow" onClick={() => actions.inspect(c.session_id, "diff")}>
                  {t("mc.action.merge")}
                </button>
              </>
            ) : (
              <>
                <button type="button" className="mc-btn outline sm grow" onClick={() => actions.inspect(c.session_id)}>
                  {t("mc.action.inspect")}
                </button>
                <button type="button" className="mc-btn tertiary sm grow" onClick={() => actions.openChat(c.session_id)}>
                  {t("mc.action.open")}
                </button>
              </>
            )}
          </div>
        </>
      )}

      {c.status === "halted" && (
        <>
          <MetaRow c={c} />
          <div className="mc-banner danger">
            <AlertIcon size={15} />
            <span>{c.halt_reason}</span>
          </div>
          <div className="mc-actions" onClick={stop} onKeyDown={stop}>
            <button type="button" className="mc-btn outline sm grow" onClick={() => actions.inspect(c.session_id)}>
              {t("mc.action.inspect")}
            </button>
            <button type="button" className="mc-btn primary sm grow" disabled={busy} onClick={() => run(() => sessions.retry(c.session_id))}>
              {t("mc.action.resume")}
            </button>
          </div>
        </>
      )}
    </motion.article>
  );
}
