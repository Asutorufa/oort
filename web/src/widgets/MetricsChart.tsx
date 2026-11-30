import { useState } from "react";
import { useT } from "../i18n";
import { Outputs } from "./Outputs";
import type { WidgetProps } from "./protocol";
import { Controls, useScope } from "./reactive";
import { isObj, str } from "./spec";
import { Done, WidgetCard } from "./WidgetCard";

/** KPI cards and a chart; with `controls` it recalculates locally and can send its values. */
export function MetricsChart({ id, spec, actions, disabled, streaming, responses }: WidgetProps) {
  // A card reopened from history starts from the values it last sent.
  const [restored] = useState(() => {
    const last = responses?.[responses.length - 1]?.payload;
    return isObj(last) ? last : undefined;
  });
  const { scope, values, computed, controls } = useScope(spec.data, [], restored);
  const [sending, setSending] = useState(false);
  const [sent, setSent] = useState(false);
  const t = useT();
  // Moving a slider or a growing payload must not replay the entry animation.
  const [streamed] = useState(!!streaming);
  const submit = str(spec.data.submit_label);

  const send = async () => {
    setSending(true);
    try {
      await actions.respond(id, "metrics_chart", { ...values, ...computed });
      setSent(true);
    } finally {
      setSending(false);
    }
  };

  return (
    <WidgetCard title={spec.title} kind="metrics" status={sent || responses?.length ? <Done>{t("widget.submitted")}</Done> : undefined}>
      <Controls data={spec.data} scope={scope} />
      <Outputs data={spec.data} vars={scope.vars} animate={!streamed && controls.length === 0} />
      {submit && !streaming && (
        <div className="wactions">
          <button type="button" className="btn primary" disabled={disabled || sending} onClick={() => void send()}>
            {sending ? t("widget.sending") : submit}
          </button>
        </div>
      )}
    </WidgetCard>
  );
}
