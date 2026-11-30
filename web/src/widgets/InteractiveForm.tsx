import { useMemo, useState } from "react";
import { Checkbox, Select } from "../components/ui";
import { useT } from "../i18n";
import type { WidgetProps } from "./protocol";
import { Done, WidgetCard } from "./WidgetCard";

interface FieldSpec {
  name: string;
  label: string;
  kind: "text" | "textarea" | "number" | "select" | "checkbox" | string;
  options?: string[];
  required?: boolean;
  default?: unknown;
  placeholder?: string;
}

type Values = Record<string, unknown>;

function initial(fields: FieldSpec[]): Values {
  return Object.fromEntries(
    fields.map((f) => [f.name, f.default ?? (f.kind === "checkbox" ? false : f.kind === "select" ? (f.options?.[0] ?? "") : "")]),
  );
}

/** Dynamic form; locks after submit to display what was sent, with edit & resubmit enabled by default. */
export function InteractiveForm({ id, spec, response, responses, actions, disabled, busy, onJumpToSeq }: WidgetProps) {
  const fields = useMemo(() => (spec.data.fields as FieldSpec[]) ?? [], [spec.data.fields]);
  const resubmittable = spec.data.resubmittable !== false;
  const [values, setValues] = useState<Values>(() => initial(fields));
  const [sending, setSending] = useState(false);
  const [editing, setEditing] = useState(false);
  const [optimistic, setOptimistic] = useState<{ baseLen: number; values: Values } | null>(null);
  const t = useT();

  const persisted = useMemo(() => responses ?? (response ? [response] : []), [responses, response]);
  const latestPersisted = persisted[persisted.length - 1];
  const activeOptimistic = optimistic && optimistic.baseLen >= persisted.length ? optimistic.values : undefined;
  const submitted = activeOptimistic ?? (latestPersisted?.payload as Values | undefined);
  const totalSubmits = persisted.length + (activeOptimistic ? 1 : 0);

  const isEditing = !submitted || editing;
  const shown = isEditing ? values : submitted;
  const locked = !isEditing || !!disabled || !!busy || sending;
  const missing = fields.filter((f) => f.required && (shown[f.name] === "" || shown[f.name] == null));

  const startEdit = () => {
    setValues({ ...initial(fields), ...submitted });
    setEditing(true);
  };

  const submit = async () => {
    const out: Values = Object.fromEntries(
      fields.map((f) => [f.name, f.kind === "number" && values[f.name] !== "" ? Number(values[f.name]) : values[f.name]]),
    );
    const baseLen = persisted.length;
    setSending(true);
    try {
      await actions.respond(id, "interactive_form", out);
      setOptimistic({ baseLen, values: out });
      setEditing(false);
    } finally {
      setSending(false);
    }
  };

  const statusNode =
    submitted && !editing ? (
      <Done>{totalSubmits > 1 ? t("widget.submittedCount", { count: totalSubmits }) : t("widget.submitted")}</Done>
    ) : undefined;

  return (
    <WidgetCard title={spec.title} kind="form" status={statusNode}>
      <form
        className={`wform ${!isEditing ? "locked" : ""}`}
        onSubmit={(e) => {
          e.preventDefault();
          if (!missing.length && !locked) void submit();
        }}
      >
        {fields.map((f) => {
          const v = shown[f.name];
          const set = (nv: unknown) => setValues((s) => ({ ...s, [f.name]: nv }));
          return (
            <div key={f.name} className={`wfield ${f.kind === "checkbox" ? "inline" : ""}`}>
              {f.kind !== "checkbox" && (
                <span className="wlabel">
                  {f.label}
                  {f.required && <span className="req">*</span>}
                </span>
              )}
              {f.kind === "textarea" ? (
                <textarea rows={3} disabled={locked} value={String(v ?? "")} placeholder={f.placeholder} onChange={(e) => set(e.target.value)} />
              ) : f.kind === "select" ? (
                <Select
                  ariaLabel={f.label}
                  disabled={locked}
                  value={v == null || v === "" ? null : String(v)}
                  onChange={(x) => set(x)}
                  options={(f.options ?? []).map((o) => ({ value: o, label: o }))}
                />
              ) : f.kind === "checkbox" ? (
                <Checkbox disabled={locked} checked={!!v} onChange={(x) => set(x)} label={f.label} />
              ) : (
                <input
                  type={f.kind === "number" ? "number" : "text"}
                  disabled={locked}
                  value={String(v ?? "")}
                  placeholder={f.placeholder}
                  onChange={(e) => set(e.target.value)}
                />
              )}
            </div>
          );
        })}
        {isEditing ? (
          <div className="wactions">
            {submitted && (
              <button type="button" className="btn ghost small" disabled={sending} onClick={() => setEditing(false)}>
                {t("common.cancel")}
              </button>
            )}
            <button type="submit" className="btn primary" disabled={locked || missing.length > 0}>
              {sending ? t("widget.sending") : submitted ? t("widget.resubmit") : String(spec.data.submit_label ?? t("widget.submit"))}
            </button>
          </div>
        ) : (
          ((resubmittable && !disabled) || (latestPersisted?.seq != null && onJumpToSeq)) && (
            <div className="wactions">
              {resubmittable && !disabled && (
                <button
                  type="button"
                  className="btn small"
                  disabled={!!busy || sending}
                  title={busy ? t("widget.waitingTurn") : undefined}
                  onClick={startEdit}
                >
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
