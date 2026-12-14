import type { AcpRateLimits } from "../../api/acp";
import { ClockIcon } from "../../brand/Icons";
import { useI18n, type T } from "../../i18n";
import { hasQuota, quotaLevel, quotaWindows, windowSpan } from "../../lib/rateLimits";

function spanLabel(t: T, minutes: number | null | undefined, which: "primary" | "secondary") {
  const span = windowSpan(minutes);
  if (!span) return t(which === "primary" ? "quota.primary" : "quota.secondary");
  return t(span.unit === "d" ? "quota.days" : span.unit === "h" ? "quota.hours" : "quota.minutes", { n: span.n });
}

/** The agent account's quota windows (`5h 28% · 7d 12%`), shown only when the backend reports them. */
export function AcpQuotaPill({ limits }: { limits: AcpRateLimits | null | undefined }) {
  const { t, fmt } = useI18n();
  if (!hasQuota(limits)) return null;
  const windows = quotaWindows(limits);
  const level = quotaLevel(limits);
  const pct = (n: number) => Math.round(n);
  const label = windows.map(({ which, window: w }) => `${spanLabel(t, w.window_minutes, which)} ${pct(w.used_percent)}%`).join(" · ");
  const lines = [t("quota.title")];
  for (const { which, window: w } of windows) {
    const span = spanLabel(t, w.window_minutes, which);
    lines.push(
      w.resets_at
        ? t("quota.windowReset", { span, pct: pct(w.used_percent), at: fmt.date(w.resets_at * 1000, { dateStyle: "medium", timeStyle: "short" }) })
        : t("quota.window", { span, pct: pct(w.used_percent) }),
    );
  }
  if (limits.reached) lines.push(t("quota.reached"));
  if (limits.credits?.unlimited) lines.push(t("quota.creditsUnlimited"));
  else if (limits.credits?.balance) lines.push(t("quota.credits", { balance: limits.credits.balance }));
  if (limits.plan_type) lines.push(t("quota.plan", { plan: limits.plan_type }));
  return (
    <span className={`dock-model acp-quota is-${level}`} title={lines.join("\n")} aria-label={lines.join(". ")}>
      <ClockIcon size={14} />
      <span className="acp-quota-label">{limits.reached && windows.length === 0 ? t("quota.reached") : label}</span>
    </span>
  );
}
