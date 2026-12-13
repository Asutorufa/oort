import { useState } from "react";
import type { HookRun } from "../../../api/plugins";
import { sandbox } from "../../../api/sandbox";
import type { SessionAutomation } from "../../../api/types";
import { BoltIcon, ClockIcon, ShieldIcon } from "../../../brand/Icons";
import { useResource } from "../../../hooks/useResource";
import { useT } from "../../../i18n";
import { usd } from "../../../lib/cadence";
import type { TriggerPayload } from "../../../lib/triggerPayload";

/** What started this chat, in its header. */
export function AutomationPill({ run }: { run: SessionAutomation }) {
  if (run.source === "trigger") return <span className="au-pill plain mono au-head-pill">{run.label || run.source_id}</span>;
  return (
    <span className="au-pill mono au-head-pill" title={run.source_name}>
      {run.label} · {run.tool_policy}
    </span>
  );
}

/** `Cost: $0.04 · 2/10 turns`; for a trigger, the sandbox its worktree runs in. */
export function AutomationFacts({ run }: { run: SessionAutomation }) {
  const t = useT();
  return (
    <span className="mono au-head-facts">
      {run.source === "trigger" ? <SandboxName /> : [run.cost_usd != null && t("auto.cost", { cost: usd(run.cost_usd) }), t("auto.turnsOf", { turns: run.turns, max: run.max_turns })].filter(Boolean).join(" · ")}
    </span>
  );
}

function SandboxName() {
  const { data } = useResource(sandbox.get);
  return data?.active.enforcing ? "oort-sandbox" : null;
}

/** A scheduled run ended without anyone watching. */
export function RunBanner({ run, runs }: { run: SessionAutomation; runs: HookRun[] }) {
  const t = useT();
  if (run.source !== "schedule" || run.status === "running") return null;
  const hook = runs.find((r) => r.event === "on_turn_complete");
  const note = run.error_message ?? (hook ? `on_turn_complete → ${hook.plugin_id}` : null);
  return (
    <div className={`au-banner ${run.status}`} role="status">
      <span className="au-banner-title">
        <ClockIcon size={16} />
        <span>{t(run.status === "ok" ? "auto.banner.ok" : run.status === "error" ? "auto.banner.error" : "auto.banner.cancelled")}</span>
      </span>
      {note && (
        <span className="mono au-banner-note" title={note}>
          {note}
        </span>
      )}
    </div>
  );
}

/** What the trigger's plugin reported back to the issue tracker. */
export function WriteBackCard({ run, onReview }: { run: SessionAutomation; onReview?: () => void }) {
  const t = useT();
  const back = run.write_back;
  if (!back) return null;
  return (
    <div className="au-writeback">
      <span className="au-writeback-text">
        <span className={`au-dot ${back.ok ? "on" : "danger"}`} />
        {back.url && /^https?:/.test(back.url) ? (
          <a href={back.url} target="_blank" rel="noreferrer">
            {t(back.ok ? "auto.wroteBack" : "auto.writeBackFailed", { target: back.target })}
          </a>
        ) : (
          <b>{t(back.ok ? "auto.wroteBack" : "auto.writeBackFailed", { target: back.target })}</b>
        )}
        {back.detail && (
          <span className="mono" title={back.detail}>
            {back.detail}
          </span>
        )}
      </span>
      {onReview && (
        <button type="button" onClick={onReview}>
          {t("auto.reviewDiff")} →
        </button>
      )}
    </div>
  );
}

/** Data from outside, framed as such for the agent and for the reader (#205). */
export function PayloadCard({ payload, seq, highlighted }: { payload: TriggerPayload; seq: number; highlighted?: boolean }) {
  const t = useT();
  const [full, setFull] = useState(false);
  return (
    <div className={`au-payload ${highlighted ? "msg-flash" : ""}`} data-msg-seq={seq}>
      <div className="au-payload-head">
        <span>
          <ShieldIcon size={15} />
          <b>{t("auto.payload")}</b>
        </span>
        <span className="mono">{[payload.delivery && `deliv_${payload.delivery.slice(-5)}`, payload.entity && `entity: ${payload.entity}`].filter(Boolean).join(" · ")}</span>
      </div>
      <button type="button" className={`mono au-payload-body ${full ? "full" : ""}`} aria-expanded={full} title={t(full ? "auto.payloadLess" : "auto.payloadMore")} onClick={() => setFull(!full)}>
        {full && payload.instructions && <span className="au-payload-task">{payload.instructions}</span>}
        <span>{`<untrusted_trigger_payload source="${payload.source}">`}</span>
        <span className="au-payload-text">{payload.body}</span>
        <span>{"</untrusted_trigger_payload>"}</span>
      </button>
    </div>
  );
}

/** Leading icon of an automated chat in the sidebar. */
export function AutomationIcon({ source }: { source: SessionAutomation["source"] }) {
  const t = useT();
  const label = t(source === "trigger" ? "auto.triggered" : "sidebar.scheduled");
  return (
    <span className="conv-sched" role="img" aria-label={label} title={label}>
      {source === "trigger" ? <BoltIcon size={14} /> : <ClockIcon size={14} />}
    </span>
  );
}
