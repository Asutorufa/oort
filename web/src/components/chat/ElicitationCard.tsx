import { useState } from "react";
import type { ToolCall, ToolResult } from "../../api/types";
import { useT } from "../../i18n";

/** A property of an ACP elicitation's `requestedSchema` (a flat JSON Schema object). */
interface Prop {
  type?: "string" | "number" | "integer" | "boolean" | "array";
  title?: string;
  description?: string;
  format?: string;
  "x-allow-other"?: boolean;
  enum?: string[];
  enumNames?: string[];
  oneOf?: { const: string; title?: string; description?: string }[];
  items?: { enum?: string[]; anyOf?: { const: string; title?: string; description?: string }[] };
  default?: unknown;
  minimum?: number;
  maximum?: number;
}

interface Schema {
  properties?: Record<string, Prop>;
  required?: string[];
}

export interface Elicitation {
  mode: "form" | "url";
  schema?: Schema;
  url?: string;
}

type Value = string | number | boolean | string[];

/** The choices of a single or multiple select property, if it is one. */
function choicesOf(p: Prop): { value: string; label: string; description?: string }[] | null {
  if (p.type === "array") {
    if (p.items?.anyOf) return p.items.anyOf.map((o) => ({ value: o.const, label: o.title ?? o.const, description: o.description }));
    if (p.items?.enum) return p.items.enum.map((v) => ({ value: v, label: v }));
    return null;
  }
  if (p.oneOf) return p.oneOf.map((o) => ({ value: o.const, label: o.title ?? o.const, description: o.description }));
  if (p.enum) return p.enum.map((v, i) => ({ value: v, label: p.enumNames?.[i] ?? v }));
  return null;
}

function initial(p: Prop): Value | undefined {
  if (p.default !== undefined) return p.default as Value;
  if (p.type === "boolean") return false;
  if (p.type === "array") return [];
  return undefined;
}

/**
 * An ACP agent asking for structured input (`elicitation/create`): a form built from the requested
 * schema, or a link to open. The answer goes back as `{"action": "accept" | "decline", "content"}`.
 */
export function ElicitationCard({
  call,
  elicitation,
  pending,
  result,
  onAnswer,
}: {
  call: ToolCall;
  elicitation: Elicitation;
  pending: boolean;
  result?: ToolResult;
  onAnswer: (content: string) => Promise<void>;
}) {
  const t = useT();
  const question = String((call.arguments as { question?: unknown } | null)?.question ?? "");
  const props = Object.entries(elicitation.schema?.properties ?? {});
  const required = new Set(elicitation.schema?.required ?? []);
  const [values, setValues] = useState<Record<string, Value | undefined>>(() =>
    Object.fromEntries(props.map(([k, p]) => [k, initial(p)])),
  );
  // Free text typed into a choice field's "other" box, kept apart from the picked value so that
  // typing text that happens to match a preset does not wipe the box.
  const [others, setOthers] = useState<Record<string, string>>({});
  const [sending, setSending] = useState(false);
  const done = !!result;
  const disabled = !pending || sending || done;
  const set = (k: string, v: Value | undefined) => setValues((cur) => ({ ...cur, [k]: v }));
  const missing = props.some(([k]) => required.has(k) && (values[k] === undefined || values[k] === "" || (Array.isArray(values[k]) && (values[k] as string[]).length === 0)));

  const send = async (action: "accept" | "decline") => {
    const content = Object.fromEntries(Object.entries(values).filter(([, v]) => v !== undefined && v !== ""));
    setSending(true);
    try {
      await onAnswer(JSON.stringify(action === "accept" && Object.keys(content).length > 0 ? { action, content } : { action }));
    } finally {
      setSending(false);
    }
  };

  const field = (k: string, p: Prop) => {
    const v = values[k];
    const choices = choicesOf(p);
    if (p.type === "array" && choices) {
      const picked = (v as string[] | undefined) ?? [];
      return (
        <div className="ask-options">
          {choices.map((c) => {
            const on = picked.includes(c.value);
            return (
              <button key={c.value} type="button" className={`chip-btn ${on ? "chosen" : ""}`} disabled={disabled} onClick={() => set(k, on ? picked.filter((x) => x !== c.value) : [...picked, c.value])}>
                <span className="check-box">{on ? "☑" : "☐"}</span>
                {c.label}
              </button>
            );
          })}
        </div>
      );
    }
    if (choices) {
      return (
        <>
          <div className="ask-options">
            {choices.map((c) => (
              <button
                key={c.value}
                type="button"
                title={c.description}
                className={`chip-btn ${c.description ? "has-desc" : ""} ${v === c.value ? "chosen" : ""}`}
                disabled={disabled}
                onClick={() => set(k, c.value)}
              >
                <span>{c.label}</span>
                {c.description && <span className="chip-desc">{c.description}</span>}
              </button>
            ))}
          </div>
          {p["x-allow-other"] && (
            <input
              className="reason elicit-other"
              type={p.format === "password" ? "password" : "text"}
              value={others[k] ?? ""}
              disabled={disabled}
              placeholder={t("ask.placeholder")}
              onFocus={() => {
                if (others[k]) set(k, others[k]);
              }}
              onChange={(e) => {
                const text = e.target.value;
                setOthers((cur) => ({ ...cur, [k]: text }));
                set(k, text);
              }}
            />
          )}
        </>
      );
    }
    if (p.type === "boolean") {
      return (
        <label className="elicit-check">
          <input type="checkbox" checked={!!v} disabled={disabled} onChange={(e) => set(k, e.target.checked)} />
          {p.description ?? p.title ?? k}
        </label>
      );
    }
    if (p.type === "number" || p.type === "integer") {
      return (
        <input
          className="reason"
          type="number"
          step={p.type === "integer" ? 1 : "any"}
          min={p.minimum}
          max={p.maximum}
          value={v === undefined ? "" : String(v)}
          disabled={disabled}
          onChange={(e) => {
            const n = p.type === "integer" ? parseInt(e.target.value, 10) : parseFloat(e.target.value);
            set(k, Number.isNaN(n) ? undefined : n);
          }}
        />
      );
    }
    return <input className="reason" type={p.format === "password" ? "password" : "text"} value={(v as string | undefined) ?? ""} disabled={disabled} placeholder={p.description ?? t("ask.placeholder")} onChange={(e) => set(k, e.target.value)} />;
  };

  return (
    <section className={`widget ask ${done && !result?.is_error ? "answered" : ""}`} data-pending={pending && !done ? "" : undefined}>
      <header className="widget-head">
        <h4>{question}</h4>
        <span className="spacer" />
        {done ? (
          <span className={`pill ${result?.is_error ? "" : "ok"}`}>{t(result?.is_error ? "elicit.declined" : "ask.answered")}</span>
        ) : pending ? (
          <span className="pill warn">{t("ask.waiting")}</span>
        ) : null}
      </header>
      <div className="widget-body">
        {done ? (
          <div className="answer">{result?.content}</div>
        ) : (
          <>
            {elicitation.mode === "url" && elicitation.url && (
              <p>
                {/* Only http(s) becomes a link: `javascript:`, `data:` and the like stay text. */}
                {/^https?:\/\//i.test(elicitation.url) ? (
                  <a href={elicitation.url} target="_blank" rel="noopener noreferrer" className="mono">
                    {elicitation.url}
                  </a>
                ) : (
                  <code>{elicitation.url}</code>
                )}
              </p>
            )}
            {props.map(([k, p]) => (
              <div key={k} className="elicit-field">
                {p.type !== "boolean" && (
                  <div className="elicit-label">
                    {p.title ?? k}
                    {required.has(k) && " *"}
                    {p.description && p.title && <span className="muted"> — {p.description}</span>}
                  </div>
                )}
                {field(k, p)}
              </div>
            ))}
            <div className="wactions">
              <button className="btn" disabled={disabled} onClick={() => void send("decline")}>
                {t("elicit.decline")}
              </button>
              <button className="btn primary" disabled={disabled || missing} onClick={() => void send("accept")}>
                {t(elicitation.mode === "url" ? "elicit.done" : "ask.submit")}
              </button>
            </div>
          </>
        )}
      </div>
    </section>
  );
}
