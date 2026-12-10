/** Helpers for an external agent account's quota (`SessionDetail.acp.rate_limits`). */
import type { AcpRateLimits, AcpRateLimitWindow } from "../api/acp.ts";

export type QuotaLevel = "ok" | "warn" | "danger";

/** Used share from which the pill turns amber, and red. */
export const WARN_PERCENT = 80;
export const DANGER_PERCENT = 95;

/** A window's length as a count and unit (`300` → 5 hours), or null when unknown. */
export function windowSpan(minutes?: number | null): { n: number; unit: "m" | "h" | "d" } | null {
  if (!minutes || minutes <= 0) return null;
  if (minutes % 1440 === 0) return { n: minutes / 1440, unit: "d" };
  if (minutes % 60 === 0) return { n: minutes / 60, unit: "h" };
  return { n: minutes, unit: "m" };
}

/** The windows present, primary first. */
export function quotaWindows(rl: AcpRateLimits): { which: "primary" | "secondary"; window: AcpRateLimitWindow }[] {
  const out: { which: "primary" | "secondary"; window: AcpRateLimitWindow }[] = [];
  if (rl.primary) out.push({ which: "primary", window: rl.primary });
  if (rl.secondary) out.push({ which: "secondary", window: rl.secondary });
  return out;
}

/** How alarming the quota is: a reached limit or the fullest window decides. */
export function quotaLevel(rl: AcpRateLimits): QuotaLevel {
  if (rl.reached) return "danger";
  const used = Math.max(0, ...quotaWindows(rl).map((w) => w.window.used_percent));
  if (used >= DANGER_PERCENT) return "danger";
  if (used >= WARN_PERCENT) return "warn";
  return "ok";
}

/** Whether there is anything to show. */
export function hasQuota(rl: AcpRateLimits | null | undefined): rl is AcpRateLimits {
  return !!rl && (quotaWindows(rl).length > 0 || !!rl.reached);
}
