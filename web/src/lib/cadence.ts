/** Cron expressions as people read them. Only the plain shapes have a name; the rest is "custom". */

export type Cadence = "hourly" | "daily" | "weekdays" | "weekly";

export interface ReadCron {
  kind: Cadence | "custom";
  /** `08:30`; empty for hourly and custom ones. */
  time: string;
  /** 0 (Sunday) to 6, for weekly. */
  day: number;
}

const DAYS = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

export function readCron(expr: string): ReadCron {
  const custom: ReadCron = { kind: "custom", time: "", day: 1 };
  const [m, h, dom, mon, dow, ...rest] = expr.trim().toLowerCase().split(/\s+/);
  if (dow === undefined || rest.length || dom !== "*" || mon !== "*" || !/^\d{1,2}$/.test(m)) return custom;
  if (h === "*" && dow === "*") return { kind: "hourly", time: "", day: 1 };
  if (!/^\d{1,2}$/.test(h)) return custom;
  const time = `${h.padStart(2, "0")}:${m.padStart(2, "0")}`;
  if (dow === "*") return { kind: "daily", time, day: 1 };
  if (dow === "1-5" || dow === "mon-fri") return { kind: "weekdays", time, day: 1 };
  const day = /^[0-7]$/.test(dow) ? Number(dow) % 7 : DAYS.indexOf(dow);
  return day < 0 ? custom : { kind: "weekly", time, day };
}

/** `expr` with another cadence; the time of day (and weekday) stay when there are any. */
export function withCadence(expr: string, kind: Cadence): string {
  const now = readCron(expr);
  const [h, m] = (now.time || "09:00").split(":").map(Number);
  switch (kind) {
    case "hourly":
      return `${now.kind === "custom" ? 0 : m} * * * *`;
    case "daily":
      return `${m} ${h} * * *`;
    case "weekdays":
      return `${m} ${h} * * 1-5`;
    case "weekly":
      return `${m} ${h} * * ${now.day}`;
  }
}

export const weekday = (day: number, locale: string, width: "long" | "short" = "long") =>
  // 2023-01-01 was a Sunday.
  new Intl.DateTimeFormat(locale, { weekday: width, timeZone: "UTC" }).format(Date.UTC(2023, 0, 1 + day));

/** `Dec 3, 08:30` in the schedule's own time zone. */
export function zoned(iso: string, timeZone: string, locale: string, o: Intl.DateTimeFormatOptions): string {
  try {
    return new Intl.DateTimeFormat(locale, { ...o, timeZone }).format(new Date(iso));
  } catch {
    return iso;
  }
}

/** `12s`, `3m 05s`, `1h 02m`. */
export function duration(from: string, to?: string | null): string {
  const s = Math.max(0, Math.round(((to ? Date.parse(to) : Date.now()) - Date.parse(from)) / 1000));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m ${String(s % 60).padStart(2, "0")}s`;
  return `${Math.floor(s / 3600)}h ${String(Math.floor((s % 3600) / 60)).padStart(2, "0")}m`;
}

/** `$0.04`; tiny amounts are not shown as free. */
export const usd = (v: number) => (v > 0 && v < 0.01 ? "<$0.01" : `$${v.toFixed(2)}`);
