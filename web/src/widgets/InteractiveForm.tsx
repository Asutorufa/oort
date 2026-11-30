import { useMemo, useState } from "react";
import { useT } from "../i18n";
import { hasOutputs, Outputs } from "./Outputs";
import type { WidgetProps } from "./protocol";
import { Controls, Field, Presets, useScope, type ControlSpec } from "./reactive";
import { isObj, list, str, type Obj } from "./spec";
import { Done, WidgetCard } from "./WidgetCard";

const NUMERIC = new Set(["number", "slider", "stepper"]);

/**
 * Dynamic form. A plain form locks after submit to show what was sent, with edit & resubmit.
 * A calculator (with kpis or a chart) stays live: it recalculates as you type and sending the
 * values is optional.
 */
export function InteractiveForm({ id, spec, response, responses, actions, disabled, streaming, onJumpToSeq }: WidgetProps) {
  const fields = list<ControlSpec>(spec.data.fields, "name", "label", "kind");
  const persisted = useMemo(() => responses ?? (response ? [response] : []), [responses, response]);
  const latestPersisted = persisted[persisted.length - 1];
  // A form reopened from history starts from what was sent last.
  const [restored] = useState(() => (isObj(latestPersisted?.payload) ? latestPersisted.payload : undefined));
  const { scope, values, computed, replace } = useScope(spec.data, fields, restored);
  const [sending, setSending] = useState(false);
  const [editing, setEditing] = useState(false);
  const [optimistic, setOptimistic] = useState<{ baseLen: number; values: Obj } | null>(null);
  const [streamed] = useState(!!streaming);
  const t = useT();
  const live = hasOutputs(spec.data) || list(spec.data.computed).length > 0;

  const activeOptimistic = optimistic && optimistic.baseLen >= persisted.length ? optimistic.values : undefined;
  const submitted = activeOptimistic ?? (isObj(latestPersisted?.payload) ? latestPersisted.payload : undefined);
  const totalSubmits = persisted.length + (activeOptimistic ? 1 : 0);

  const isEditing = live || !submitted || editing;
  const shown = isEditing ? values : submitted;
  const locked = !isEditing || !!disabled || sending;
  const missing = fields.filter((f) => f.required && (shown[f.name] === "" || shown[f.name] == null));

  const startEdit = () => {
    replace({ ...submitted });
    setEditing(true);
  };

  const submit = async () => {
    const out: Obj = Object.fromEntries(
      fields.map((f) => [f.name, NUMERIC.has(f.kind) && values[f.name] !== "" ? Number(values[f.name]) : values[f.name]]),
    );
    const baseLen = persisted.length;
    setSending(true);
    try {
      await actions.respond(id, "interactive_form", { ...out, ...computed });
      setOptimistic({ baseLen, values: out });
      setEditing(false);
    } finally {
      setSending(false);
    }
  };

  const statusNode =
    submitted && (live || !editing) ? (
      <Done>{totalSubmits > 1 ? t("widget.submittedCount", { count: totalSubmits }) : t("widget.submitted")}</Done>
    ) : undefined;
  const submitLabel = str(spec.data.submit_label) || (live ? t("widget.sendValues") : t("widget.submit"));

  return (
    <WidgetCard title={spec.title} kind="form" status={statusNode}>
      <form
        className={`wform ${!isEditing ? "locked" : ""}`}
        onSubmit={(e) => {
          e.preventDefault();
          if (!missing.length && !locked) void submit();
        }}
      >
        {/* Local inputs stay usable in a closed chat when they drive a calculator. */}
        <Presets data={spec.data} scope={scope} disabled={!live && locked} />
        {fields.map((f) => (
          <Field key={f.name} spec={f} value={shown[f.name] ?? ""} onChange={(v) => scope.set(f.name, v)} disabled={!live && locked} />
        ))}
        <Controls data={{ controls: spec.data.controls }} scope={scope} />
        {hasOutputs(spec.data) && (
          <div className="woutputs">
            <Outputs data={spec.data} vars={scope.vars} animate={!streamed && !live} />
          </div>
        )}
        {/* Nothing to send until the whole form has arrived. */}
        {streaming ? null : isEditing ? (
          <div className="wactions">
            {submitted && !live && (
              <button type="button" className="btn ghost small" disabled={sending} onClick={() => setEditing(false)}>
                {t("common.cancel")}
              </button>
            )}
            <button type="submit" className={live ? "btn small" : "btn primary"} disabled={locked || missing.length > 0}>
              {sending ? t("widget.sending") : submitted && !live ? t("widget.resubmit") : submitLabel}
            </button>
            {live && latestPersisted?.seq != null && onJumpToSeq && (
              <button type="button" className="btn ghost small" onClick={() => onJumpToSeq(latestPersisted.seq)}>
                {t("widget.jumpToReply")} ↗
              </button>
            )}
          </div>
        ) : (
          (!disabled || (latestPersisted?.seq != null && onJumpToSeq)) && (
            <div className="wactions">
              {!disabled && (
                <button type="button" className="btn small" disabled={sending} onClick={startEdit}>
                  {t("widget.editResubmit")}
                </button>
              )}
              {latestPersisted?.seq != null && onJumpToSeq && (
                <button type="button" className="btn ghost small" onClick={() => onJumpToSeq(latestPersisted.seq)}>
                  {t("widget.jumpToReply")} ↗
                </button>
              )}
            </div>
          )
        )}
      </form>
    </WidgetCard>
  );
}
