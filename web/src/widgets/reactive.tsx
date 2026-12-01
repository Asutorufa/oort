/**
 * Local reactive state of a widget: sliders and other inputs are variables, `computed` entries
 * and expressions are re-evaluated on every change, and nested blocks see the card's variables.
 * Nothing here talks to the server.
 */
import { createContext, useCallback, useContext, useState, type CSSProperties } from "react";
import { Checkbox, SegmentedControl, Select, Switch } from "../components/ui";
import { useT } from "../i18n";
import { evaluate, type Vars } from "./expr";
import { formatValue, normalizeAffixes, withUnit } from "./format";
import { splitUnit } from "./labelUnit";
import { isObj, list, str, type Obj } from "./spec";

export interface ControlSpec {
  name: string;
  label: string;
  kind: string;
  options?: string[];
  min?: number;
  max?: number;
  step?: number;
  default?: unknown;
  unit?: string;
  /** Shown inside the input, before the value (a currency sign). */
  prefix?: string;
  required?: boolean;
  placeholder?: string;
}

export interface Scope {
  vars: Vars;
  set: (name: string, value: unknown) => void;
}

export const ScopeContext = createContext<Scope | null>(null);

const NUMERIC = new Set(["number", "slider", "stepper"]);
const options = (c: ControlSpec) => (Array.isArray(c.options) ? c.options.map(String) : []);
const bound = (v: unknown, fallback: number) => (typeof v === "number" && Number.isFinite(v) ? v : fallback);

export function defaultOf(c: ControlSpec): unknown {
  if (c.default !== undefined && c.default !== null) return c.default;
  if (c.kind === "checkbox" || c.kind === "toggle") return false;
  if (c.kind === "select" || c.kind === "segmented") return options(c)[0] ?? "";
  if (c.kind === "slider") return bound(c.min, 0);
  if (c.kind === "stepper") return bound(c.min, 0);
  return "";
}

/**
 * The variables of `data` on top of the surrounding scope. Values are kept as the user's
 * changes over the defaults, so inputs that appear while the widget streams start correctly.
 * `layer` (a stepper's per-step values) sits between the two.
 */
export function useScope(data: Obj, inputs: ControlSpec[] = [], layer?: Obj) {
  const parent = useContext(ScopeContext);
  const [changes, setChanges] = useState<Obj>({});
  const controls = list<ControlSpec>(data.controls, "name", "label", "kind");
  const all = [...inputs, ...controls];
  const own = new Set([...all.map((c) => c.name), ...Object.keys(layer ?? {})]);

  const values: Obj = {};
  for (const c of all) values[c.name] = defaultOf(c);
  Object.assign(values, layer, changes);

  const vars: Vars = { ...parent?.vars, ...values };
  for (const c of all) {
    const v = vars[c.name];
    if (NUMERIC.has(c.kind) && typeof v === "string") vars[c.name] = v.trim() ? Number(v) : 0;
  }
  const computed: Obj = {};
  for (const c of list<{ name: string; expr: string }>(data.computed, "name", "expr")) {
    const v = evaluate(c.expr, vars);
    if (v === undefined) delete vars[c.name];
    else vars[c.name] = computed[c.name] = v;
  }

  const set = (name: string, value: unknown) => {
    if (parent && !own.has(name)) parent.set(name, value);
    else setChanges((s) => ({ ...s, [name]: value }));
  };
  /** Forgets changes (of `names`, or all of them). */
  const reset = useCallback((names?: string[]) => {
    setChanges((s) => (names ? Object.fromEntries(Object.entries(s).filter(([k]) => !names.includes(k))) : {}));
  }, []);

  return { scope: { vars, set } as Scope, values, computed, controls, reset, replace: setChanges };
}

/** One input bound to a variable; the same component serves controls and form fields. */
export function Input({ spec: c, value, onChange, disabled }: { spec: ControlSpec; value: unknown; onChange: (v: unknown) => void; disabled?: boolean }) {
  if (c.kind === "textarea") return <textarea rows={3} aria-label={c.label} disabled={disabled} value={str(value)} placeholder={c.placeholder} onChange={(e) => onChange(e.target.value)} />;
  if (c.kind === "select")
    return (
      <Select
        ariaLabel={c.label}
        disabled={disabled}
        value={value == null || value === "" ? null : String(value)}
        onChange={(x) => onChange(x)}
        options={options(c).map((o) => ({ value: o, label: o }))}
      />
    );
  if (c.kind === "segmented")
    return <SegmentedControl size="sm" ariaLabel={c.label} disabled={disabled} value={String(value)} onChange={onChange} options={options(c).map((o) => ({ value: o, label: o }))} />;
  if (c.kind === "checkbox") return <Checkbox disabled={disabled} checked={!!value} onChange={onChange} label={c.label} />;
  if (c.kind === "toggle") return <Switch size="sm" disabled={disabled} checked={!!value} onChange={onChange} label={c.label} />;
  if (c.kind === "slider") {
    const min = bound(c.min, 0);
    const max = bound(c.max, 100);
    const step = bound(c.step, (max - min) / 100 > 1 ? 1 : Number(((max - min) / 100).toPrecision(1)));
    const n = Number(value);
    return (
      <div className="wslider">
        <input
          type="range"
          aria-label={c.label}
          min={min}
          max={max}
          step={step}
          disabled={disabled}
          value={Number.isFinite(n) ? n : min}
          // The filled part of the track.
          style={{ "--fill": `${Math.min(100, Math.max(0, (((Number.isFinite(n) ? n : min) - min) / (max - min || 1)) * 100))}%` } as CSSProperties}
          onChange={(e) => onChange(Number(e.target.value))}
        />
      </div>
    );
  }
  if (c.kind === "stepper") return <StepInput spec={c} value={value} onChange={onChange} disabled={disabled} />;
  const { prefix, unit } = normalizeAffixes(c.prefix, c.unit);
  const input = (
    <input
      type={c.kind === "number" ? "number" : "text"}
      aria-label={c.label}
      disabled={disabled}
      min={c.min}
      max={c.max}
      step={c.step}
      value={str(value)}
      placeholder={c.placeholder}
      onChange={(e) => onChange(e.target.value)}
    />
  );
  if (!prefix && !unit) return input;
  return (
    <label className="winput">
      {prefix && <span>{prefix}</span>}
      {input}
      {unit && <span>{unit}</span>}
    </label>
  );
}

/** `[ − | value | + ]` in one frame; the value can also be typed. */
function StepInput({ spec: c, value, onChange, disabled }: Parameters<typeof Input>[0]) {
  const { prefix, unit } = normalizeAffixes(c.prefix, c.unit);
  const t = useT();
  // What is being typed, until it is committed.
  const [draft, setDraft] = useState<string | null>(null);
  const min = bound(c.min, -Infinity);
  const max = bound(c.max, Infinity);
  const step = bound(c.step, 1);
  const n = Number(value) || 0;
  const clamp = (v: number) => Math.min(max, Math.max(min, Number(v.toPrecision(12))));
  const parsed = (text: string) => (text.trim() && Number.isFinite(Number(text)) ? Number(text) : undefined);
  const commit = () => {
    const v = draft === null ? undefined : parsed(draft);
    if (v !== undefined) onChange(clamp(v));
    setDraft(null);
  };
  const move = (d: number) => {
    setDraft(null);
    onChange(clamp(n + d));
  };
  const text = draft ?? String(n);
  return (
    <div className={`wstep ${disabled ? "disabled" : ""}`} role="group" aria-label={c.label}>
      <button type="button" aria-label={t("widget.decrease", { name: c.label })} disabled={disabled || n <= min} onClick={() => move(-step)}>
        −
      </button>
      <label className="wstep-value">
        {prefix && <span>{prefix}</span>}
        <input
          inputMode="decimal"
          aria-label={c.label}
          disabled={disabled}
          value={text}
          size={Math.max(2, text.length)}
          onFocus={(e) => e.target.select()}
          onChange={(e) => {
            setDraft(e.target.value);
            // A number within bounds applies as it is typed; anything else waits for blur.
            const v = parsed(e.target.value);
            if (v !== undefined && v >= min && v <= max) onChange(v);
          }}
          onBlur={commit}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              commit();
            } else if (e.key === "ArrowUp" || e.key === "ArrowDown") {
              e.preventDefault();
              move(e.key === "ArrowUp" ? step : -step);
            }
          }}
        />
        {unit && <span>{unit}</span>}
      </label>
      <button type="button" aria-label={t("widget.increase", { name: c.label })} disabled={disabled || n >= max} onClick={() => move(step)}>
        +
      </button>
    </div>
  );
}

/** A labelled input (checkboxes and toggles carry their own label); a slider shows its value beside the label. */
export function Field({ spec: given, value, onChange, disabled }: Parameters<typeof Input>[0]) {
  // A unit written into the label of a numeric input belongs inside the input.
  const split = NUMERIC.has(given.kind) && !given.unit && !given.prefix ? splitUnit(given.label) : undefined;
  const merged = split && (split.unit || split.prefix) ? { ...given, ...split } : given;
  const affixes = normalizeAffixes(merged.prefix, merged.unit);
  const spec = affixes.prefix === merged.prefix && affixes.unit === merged.unit ? merged : { ...merged, ...affixes };
  const labelled = spec.kind !== "checkbox" && spec.kind !== "toggle";
  const label = labelled && (
    <span className="wlabel">
      {spec.label}
      {spec.required && <span className="req">*</span>}
    </span>
  );
  return (
    <div className={`wfield kind-${spec.kind} ${labelled ? "" : "inline"}`}>
      {spec.kind === "slider" ? (
        <div className="wfield-head">
          {label}
          <output>{withUnit(formatValue(Number.isFinite(Number(value)) ? Number(value) : bound(spec.min, 0), { prefix: spec.prefix }), spec.unit)}</output>
        </div>
      ) : (
        label
      )}
      <Input spec={spec} value={value} onChange={onChange} disabled={disabled} />
    </div>
  );
}

/** The card's `presets` and `controls`. */
export function Controls({ data, scope, disabled }: { data: Obj; scope: Scope; disabled?: boolean }) {
  const controls = list<ControlSpec>(data.controls, "name", "label", "kind");
  if (!controls.length && !Array.isArray(data.presets)) return null;
  return (
    <div className="wcontrols">
      <Presets data={data} scope={scope} disabled={disabled} />
      {controls.map((c) => (
        <Field key={c.name} spec={c} value={scope.vars[c.name]} onChange={(v) => scope.set(c.name, v)} disabled={disabled} />
      ))}
    </div>
  );
}

/** Buttons that set several variables at once. */
export function Presets({ data, scope, disabled }: { data: Obj; scope: Scope; disabled?: boolean }) {
  const presets = list<{ label: string; values: Obj }>(data.presets, "label", "values").filter((p) => isObj(p.values));
  if (!presets.length) return null;
  return (
    <div className="wpresets">
      {presets.map((p, i) => {
        const on = Object.entries(p.values).every(([k, v]) => String(scope.vars[k]) === String(v));
        return (
          <button key={i} type="button" className={`chip-btn small ${on ? "chosen" : ""}`} aria-pressed={on} disabled={disabled} onClick={() => Object.entries(p.values).forEach(([k, v]) => scope.set(k, v))}>
            {p.label}
          </button>
        );
      })}
    </div>
  );
}
