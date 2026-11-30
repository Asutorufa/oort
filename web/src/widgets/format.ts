import { currentLocale } from "../i18n";
import { evaluate, type Value, type Vars } from "./expr";

export interface FormatSpec {
  format?: string;
  currency?: string;
  decimals?: number;
  prefix?: string;
  suffix?: string;
}

/** A computed value as text; `percent` takes the percentage itself (12.5 reads 12.5%). */
export function formatValue(v: Value | undefined, spec: FormatSpec = {}): string {
  if (v === undefined) return "—";
  let text = String(v);
  if (typeof v === "number") {
    const digits = typeof spec.decimals === "number" ? Math.min(Math.max(Math.round(spec.decimals), 0), 8) : undefined;
    const options: Intl.NumberFormatOptions =
      spec.format === "currency"
        ? { style: "currency", currency: spec.currency || "USD" }
        : spec.format === "compact"
          ? { notation: "compact" }
          : { maximumFractionDigits: spec.format === "integer" ? 0 : 2 };
    if (digits !== undefined) {
      options.minimumFractionDigits = digits;
      options.maximumFractionDigits = digits;
    }
    try {
      text = new Intl.NumberFormat(currentLocale(), options).format(v);
    } catch {
      // An unknown currency code from the model.
      text = new Intl.NumberFormat(currentLocale()).format(v);
    }
    if (spec.format === "percent") text += "%";
  }
  return `${spec.prefix ?? ""}${text}${spec.suffix ?? ""}`;
}

/** Fills `{{ expr }}` and `{{ expr | format }}` in text; what cannot be computed stays as written. */
export function fillTemplate(text: string, vars: Vars): string {
  return text.replace(/\{\{([^{}]+?)\}\}/g, (whole, body: string) => {
    // A single `|` separates the format; `||` belongs to the expression.
    const [expr, format] = body.split(/(?<!\|)\|(?!\|)/);
    const v = evaluate(expr.trim(), vars);
    if (v === undefined) return whole;
    const [kind, currency] = (format ?? "").trim().split(":");
    return formatValue(v, { format: kind || undefined, currency });
  });
}
