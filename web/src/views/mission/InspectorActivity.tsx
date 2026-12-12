import { sessions } from "../../api";
import type { MissionSessionCard } from "../../api/missionControl";
import type { SessionDetail } from "../../api/types";
import { AskUserCard } from "../../components/chat/ToolCards";
import { useT } from "../../i18n";
import { PROPOSE_PLAN } from "../../lib/plan";
import { RequestPreview } from "./RequestPreview";
import { activityLabel, decide, useAction } from "./shared";

/** Activity: what waits for the user, the latest step and the subagents. */
export function InspectorActivity({
  c,
  detail,
  onError,
  openChat,
  reload,
}: {
  c: MissionSessionCard;
  detail: SessionDetail | null;
  onError: (m: string) => void;
  openChat: (id: string) => void;
  reload: () => void;
}) {
  const t = useT();
  const { busy, run } = useAction(onError);
  const pending = detail?.pending_approvals ?? [];
  const running = c.status === "running";

  return (
    <div className="mc-tab-body">
      <section className="mc-section">
        {c.pending_requests.length === 0 && <p className="mc-muted">{t("mc.drawer.noRequests")}</p>}
        {c.pending_requests.map((r) => {
          const full = pending.find((p) => p.call.id === r.request_id);
          if (r.tool_name === PROPOSE_PLAN) {
            // The review needs the whole card of the chat.
            return (
              <div key={r.request_id} className="mc-drawer-request">
                <p className="mc-body">{t("plan.mcReview")}</p>
                <div className="mc-actions">
                  <button type="button" className="mc-btn primary sm" onClick={() => openChat(c.session_id)}>
                    {t("plan.mcOpen")}
                  </button>
                </div>
              </div>
            );
          }
          if (r.kind === "elicitation" || r.is_secret) {
            return (
              <div key={r.request_id} className="mc-drawer-request">
                <div className="mc-drawer-request-head">
                  <span className="mc-pill accent mono mc-truncate">{r.child_agent ?? r.tool_name}</span>
                  <span className="mc-pill neutral mono">{r.is_secret ? `${t("mc.secret")} · ${t("mc.noBatch")}` : t("mc.noBatch")}</span>
                </div>
                {full ? (
                  <AskUserCard
                    call={full.call}
                    pending
                    onAnswer={async (content) => {
                      await sessions.input(c.session_id, { type: "approval", call_id: r.request_id, decision: "answer", content });
                      reload();
                    }}
                    onSkip={async () => {
                      await sessions.input(c.session_id, { type: "approval", call_id: r.request_id, decision: "deny", reason: "The user declined." });
                      reload();
                    }}
                  />
                ) : (
                  <p className="mc-muted">{t("mc.drawer.loading")}</p>
                )}
              </div>
            );
          }
          return (
            <div key={r.request_id} className="mc-drawer-request">
              <div className="mc-drawer-request-head">
                <span className="mc-pill warn mono">{t("mc.badge.approval")}</span>
                {!r.batch_eligible && <span className="mc-pill neutral mono">{t("mc.noBatch")}</span>}
              </div>
              <RequestPreview sessionId={c.session_id} r={r} lines={24} />
              {r.reason && <p className="mc-muted">{r.reason}</p>}
              <div className="mc-actions">
                <button
                  type="button"
                  className="mc-btn outline sm"
                  disabled={busy}
                  onClick={() => run(() => decide(c.session_id, r, false))}
                >
                  {t("mc.action.deny")}
                </button>
                <button
                  type="button"
                  className="mc-btn primary sm"
                  disabled={busy}
                  onClick={() => run(() => decide(c.session_id, r, true))}
                >
                  {t("mc.action.approve")}
                </button>
              </div>
            </div>
          );
        })}
      </section>

      {(c.step || c.sub_status) && (
        <section className="mc-section">
          <h4>{t("mc.drawer.lastStep")}</h4>
          <div className="mc-activity mono">
            <span className={`mc-dot ${running ? "accent pulse" : "ok"}`} />
            <span className="mc-ellipsis">
              {activityLabel(t, c)}
              {c.step && c.sub_status ? ` · ${c.step}` : ""}
            </span>
          </div>
        </section>
      )}

      {c.subagents.total > 0 && (
        <section className="mc-section">
          <h4 className="mc-step-head">
            <span className="mc-dot lg accent" />
            {t("mc.drawer.subagents", { count: c.subagents.total })}
            {c.subagents.running > 0 && <span className="mc-pill accent mono">{t("mc.zone.running", { count: c.subagents.running })}</span>}
          </h4>
          <ul className="mc-timeline">
            {c.subagents.items.map((s) => (
              <li key={s.session_id} className={`is-${s.status}`}>
                <span className={`mc-dot ${s.status === "running" ? "accent pulse" : s.status === "halted" ? "danger" : "ok"}`} />
                <span className="mc-timeline-title">{s.title || s.session_id}</span>
                <span className="mc-meta mono">{s.status}</span>
                <button type="button" className="mc-open" onClick={() => openChat(s.session_id)}>
                  {t("mc.drawer.trace")}
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}
    </div>
  );
}
