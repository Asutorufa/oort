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
      // Some locales put a space after the symbol ("元 144,732"): the two belong together.
      const parts = new Intl.NumberFormat(currentLocale(), options).formatToParts(v);
      text = parts
        .filter((p, i) => !(p.type === "literal" && !p.value.trim() && (parts[i - 1]?.type === "currency" || parts[i + 1]?.type === "currency")))
        .map((p) => p.value)
        .join("");
    } catch {
      // An unknown currency code from the model.
      text = new Intl.NumberFormat(currentLocale()).format(v);
    }
    if (spec.format === "percent") text += "%";
  }
  return joinCurrency(`${spec.prefix ?? ""}${text}${spec.suffix ?? ""}`);
}

/** Removes the gap between a leading currency sign and its number, also in model-written text. */
export const joinCurrency = (text: string) => text.replace(/^([-−+]?)\s*([¥￥$€£₩₹元])\s+(?=[-−+]?\d)/, "$1$2");

/** A value with its unit: percent, degrees and CJK units attach, words keep a space. */
export const withUnit = (value: string, unit?: string) => (!unit ? value : /^[%‰°℃℉\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af]/.test(unit) ? `${value}${unit}` : `${value} ${unit}`);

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
