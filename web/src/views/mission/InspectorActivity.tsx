import { useState } from "react";
import { sessions } from "../../api";
import type { MissionSessionCard } from "../../api/missionControl";
import type { SessionDetail } from "../../api/types";
import { AskUserCard } from "../../components/chat/ToolCards";
import { useT } from "../../i18n";
import { readableSummary } from "../../lib/missionBoard";
import { activityLabel, backendLabel, useAction } from "./MissionCard";

/** Activity & Steer: what waits for the user, the subagents, and a steer composer. */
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
  const [text, setText] = useState("");
  const pending = detail?.pending_approvals ?? [];
  const running = c.status === "running";
  const send = () =>
    run(async () => {
      const body = text.trim();
      if (!body) return;
      await sessions.input(c.session_id, { type: "steer", text: body });
      setText("");
      reload();
    });

  return (
    <div className="mc-tab-body">
      <section className="mc-section">
        {c.pending_requests.length === 0 && <p className="mc-muted">{t("mc.drawer.noRequests")}</p>}
        {c.pending_requests.map((r) => {
          const full = pending.find((p) => p.call.id === r.request_id);
          if (r.kind === "elicitation" || r.is_secret) {
            return (
              <div key={r.request_id} className="mc-drawer-request">
                <div className="mc-pills">
                  {r.child_agent && <span className="mc-pill accent mono">{r.child_agent}</span>}
                  {r.is_secret && <span className="mc-pill accent mono">{t("mc.secret")}</span>}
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
              <div className="mc-request-head">
                <span className="mono">{r.tool_name}</span>
                {r.child_agent && <span className="mc-pill accent mono">{r.child_agent}</span>}
                {r.reviewer_verdict?.p_deny != null && (
                  <span className="mc-pill accent mono">P(deny)={r.reviewer_verdict.p_deny.toFixed(2)}</span>
                )}
                {!r.batch_eligible && <span className="mc-pill mono">{t("mc.noBatch")}</span>}
              </div>
              <code className="mc-request-summary">{readableSummary(r.summary)}</code>
              {r.reason && <p className="mc-muted">{r.reason}</p>}
              <div className="mc-actions">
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
            </div>
          );
        })}
      </section>

      {(c.step || c.sub_status) && (
        <section className="mc-section">
          <h4>{t("mc.drawer.lastStep")}</h4>
          <div className="mc-activity mono">
            <span className={`mc-dot ${running ? "accent pulse" : "ok"}`} />
            <span className="mc-activity-text">
              {activityLabel(t, c)}
              {c.step && c.sub_status ? ` · ${c.step}` : ""}
            </span>
          </div>
        </section>
      )}

      {c.subagents.total > 0 && (
        <section className="mc-section">
          <h4>{t("mc.drawer.subagents", { count: c.subagents.total })}</h4>
          <ul className="mc-timeline">
            {c.subagents.items.map((s) => (
              <li key={s.session_id} className={`is-${s.status}`}>
                <span className={`mc-dot ${s.status === "running" ? "accent pulse" : s.status === "halted" ? "danger" : "ok"}`} />
                <span className="mc-timeline-title">{s.title || s.session_id}</span>
                <span className="mc-meta mono">{s.status}</span>
                <button type="button" className="ghost small" onClick={() => openChat(s.session_id)}>
                  {t("mc.drawer.trace")}
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}

      <section className="mc-section mc-steer">
        <label className="mc-meta mono" htmlFor={`mc-steer-${c.session_id}`}>
          {running ? t("mc.drawer.steerLabel", { backend: backendLabel(t, c) }) : t("mc.drawer.followUpLabel", { backend: backendLabel(t, c) })}
        </label>
        <textarea
          id={`mc-steer-${c.session_id}`}
          rows={3}
          value={text}
          placeholder={t("mc.drawer.steerPlaceholder")}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
              e.preventDefault();
              send();
            }
          }}
        />
        <div className="mc-actions">
          <button type="button" className="small primary" disabled={busy || !text.trim()} onClick={send}>
            {running ? t("mc.drawer.sendSteer") : t("mc.drawer.send")}
          </button>
        </div>
      </section>
    </div>
  );
}
