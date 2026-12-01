import { currentLocale } from "../i18n";
import { formatValueWithLocale, joinCurrency, normalizeAffixes, withUnit, type FormatSpec } from "./currency";
import { evaluate, type Value, type Vars } from "./expr";

export { joinCurrency, normalizeAffixes, withUnit, type FormatSpec };

/** A computed value as text; `percent` takes the percentage itself (12.5 reads 12.5%). */
export function formatValue(v: Value | undefined, spec: FormatSpec = {}): string {
  return formatValueWithLocale(v, spec, currentLocale());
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
