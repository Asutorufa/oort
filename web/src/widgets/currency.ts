/**
 * Currency and unit formatting helpers shared by reactive widget outputs, controls, and tests.
 *
 * - Currency symbols (`¥`, `$`, `€`, ...) always precede the number (e.g. `¥1,500`).
 * - Word/CJK currency units (`元`, `万元`, `亿元`, `円`, `원`, ...) always follow the number (e.g. `342,000 元`).
 */

export interface FormatSpec {
  format?: string;
  currency?: string;
  decimals?: number;
  prefix?: string;
  suffix?: string;
}

const CURRENCY_SYMBOLS = "¥￥$€£₩₹₽฿";
const BARE_CURRENCY_SYMBOL = new RegExp(`^[${CURRENCY_SYMBOLS}]$`);
const CURRENCY_SYMBOL_RATE = new RegExp(`^([${CURRENCY_SYMBOLS}])(\\/\\S+)$`);
const CJK_CURRENCY_UNIT = /^(?:万元|亿元|元|万円|円|만원|원)$/;
const CJK_CURRENCY_RATE = /^(?:万元|亿元|元|万円|円|만원|원)(?:\/\S+)?$/;

const SYMBOL_TO_ISO: Record<string, string> = {
  "¥": "CNY",
  "￥": "CNY",
  $: "USD",
  "€": "EUR",
  "£": "GBP",
  "₩": "KRW",
  "₹": "INR",
  "₽": "RUB",
  "฿": "THB",
};

const LEADING_CJK_CURRENCY = /^([-−+]?)\s*(万元|亿元|元|万円|円|만원|원)\s*([-−+])?\s*(\d[\d,]*(?:\.\d+)?)(.*)$/;
const TRAILING_CURRENCY_SYMBOL = new RegExp(`^([-−+]?)\\s*(\\d[\\d,]*(?:\\.\\d+)?)\\s*([${CURRENCY_SYMBOLS}])(\\/\\S+)?$`);
const LEADING_CURRENCY_SYMBOL = new RegExp(`^([-−+]?)\\s*((?:CN|JP|HK|TW|SG|AU|CA|NZ|US)?[${CURRENCY_SYMBOLS}])\\s*([-−+])?\\s*(\\d[\\d,]*(?:\\.\\d+)?.*)$`);

export const isCurrencySymbol = (s: string | undefined): boolean => !!s && BARE_CURRENCY_SYMBOL.test(s.trim());

/** Normalizes misplaced currency symbols or CJK currency units in formatted figures and model-written text. */
export function joinCurrency(text: string): string {
  const cjk = LEADING_CJK_CURRENCY.exec(text);
  if (cjk) {
    const [, s1, unit, s2, num, rest] = cjk;
    const trimmedRest = rest.trim();
    if (!trimmedRest || trimmedRest === unit || /^[/(（]/.test(trimmedRest)) {
      const sign = s1 || s2 || "";
      const suffix = !trimmedRest || trimmedRest === unit ? "" : trimmedRest.startsWith("/") ? trimmedRest : ` ${trimmedRest}`;
      return `${sign}${num} ${unit}${suffix}`;
    }
  }

  const trailing = TRAILING_CURRENCY_SYMBOL.exec(text);
  if (trailing) {
    const [, sign, num, sym, rate] = trailing;
    return `${sign}${sym}${num}${rate ?? ""}`;
  }

  const leading = LEADING_CURRENCY_SYMBOL.exec(text);
  if (leading) {
    const [, s1, sym, s2, rest] = leading;
    const sign = s1 || s2 || "";
    return `${sign}${sym}${rest}`;
  }

  return text;
}

/** Moves misplaced currency symbols from `unit` to `prefix` and CJK currency words from `prefix` to `unit`. */
export function normalizeAffixes(prefix?: string, unit?: string): { prefix?: string; unit?: string } {
  const p = prefix?.trim() || undefined;
  const u = unit?.trim() || undefined;
  if (!p && u) {
    if (BARE_CURRENCY_SYMBOL.test(u)) return { prefix: u, unit: undefined };
    const rate = CURRENCY_SYMBOL_RATE.exec(u);
    if (rate) return { prefix: rate[1], unit: rate[2] };
  }
  if (!u && p && CJK_CURRENCY_RATE.test(p)) {
    return { prefix: undefined, unit: p };
  }
  return { prefix, unit };
}

/** Formats a scalar number/string/boolean according to `spec` for a specific BCP-47 `locale`. */
export function formatValueWithLocale(v: number | string | boolean | undefined, spec: FormatSpec = {}, locale = "en"): string {
  if (v === undefined) return "—";
  let text = String(v);
  if (typeof v === "number") {
    const digits = typeof spec.decimals === "number" ? Math.min(Math.max(Math.round(spec.decimals), 0), 8) : undefined;
    const rawCurrency = spec.currency?.trim();
    const isCjkCurrency = spec.format === "currency" && !!rawCurrency && CJK_CURRENCY_UNIT.test(rawCurrency);

    const resolvedCurrency = isCjkCurrency
      ? undefined
      : spec.format === "currency"
        ? (rawCurrency && SYMBOL_TO_ISO[rawCurrency]) || (rawCurrency?.toUpperCase() === "RMB" ? "CNY" : rawCurrency?.toUpperCase()) || "USD"
        : undefined;

    const options: Intl.NumberFormatOptions = resolvedCurrency
      ? { style: "currency", currency: resolvedCurrency, currencyDisplay: "narrowSymbol" }
      : spec.format === "compact"
        ? { notation: "compact" }
        : { maximumFractionDigits: spec.format === "integer" ? 0 : 2 };

    if (digits !== undefined) {
      options.minimumFractionDigits = digits;
      options.maximumFractionDigits = digits;
    }

    try {
      const parts = new Intl.NumberFormat(locale, options).formatToParts(v);
      text = parts
        .filter(
          (p, i) =>
            !(
              p.type === "literal" &&
              !p.value.trim() &&
              ((parts[i - 1]?.type === "currency" && !/[A-Za-z]$/.test(parts[i - 1].value)) ||
                (parts[i + 1]?.type === "currency" && !/[A-Za-z]$/.test(parts[i + 1].value)))
            ),
        )
        .map((p) => p.value)
        .join("");
    } catch {
      text = new Intl.NumberFormat(locale).format(v);
    }

    if (isCjkCurrency) text = `${text} ${rawCurrency}`;
    if (spec.format === "percent") text += "%";
  }
  return joinCurrency(`${spec.prefix ?? ""}${text}${spec.suffix ?? ""}`);
}

/** Attaches a unit to a formatted value: currency symbols precede, CJK/%/° attach, words keep a space. */
export function withUnit(value: string, unit?: string): string {
  if (!unit) return value;
  const trimmed = unit.trim();
  if (!trimmed) return value;
  if (BARE_CURRENCY_SYMBOL.test(trimmed)) return joinCurrency(`${trimmed}${value}`);
  const rate = CURRENCY_SYMBOL_RATE.exec(trimmed);
  if (rate) return joinCurrency(`${rate[1]}${value}${rate[2]}`);
  return /^[%‰°℃℉/\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af]/.test(trimmed) ? `${value}${trimmed}` : `${value} ${trimmed}`;
}
