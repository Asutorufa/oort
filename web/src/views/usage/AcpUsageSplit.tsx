/** Native Oort spend next to what external ACP agents reported (#126). Shown once any ACP
 * agent booked a cost (`vendor: "acp"` rows of the model table). */
import type { ModelUsage } from "../../api/analytics";
import { useT } from "../../i18n";
import { usd } from "./format";

export function AcpUsageSplit({ models }: { models: ModelUsage[] }) {
  const t = useT();
  const acp = models.filter((m) => m.vendor === "acp");
  if (acp.length === 0) return null;
  const sum = (ms: ModelUsage[]) => ms.reduce((n, m) => n + m.cost_usd, 0);
  const acpCost = sum(acp);
  const nativeCost = sum(models.filter((m) => m.vendor !== "acp"));
  const total = acpCost + nativeCost;
  const pct = (n: number) => (total > 0 ? Math.round((n / total) * 100) : 0);
  const tile = (label: string, cost: number, detail: string) => (
    <div className="u-acp-tile">
      <span className="u-acp-label">{label}</span>
      <b className="mono">{usd(cost)}</b>
      <span className="u-acp-sub">{detail}</span>
    </div>
  );
  return (
    <section className="u-card" aria-label={t("acp3.usage.title")}>
      <header className="u-card-head">
        <h2>{t("acp3.usage.title")}</h2>
      </header>
      <div className="u-acp-split">
        {tile(t("acp3.usage.native"), nativeCost, t("acp3.usage.share", { pct: pct(nativeCost) }))}
        {tile(t("acp3.usage.acp"), acpCost, `${acp.map((m) => m.model).join(", ")} · ${t("acp3.usage.share", { pct: pct(acpCost) })}`)}
      </div>
      <div className="u-acp-bar" role="presentation">
        <span style={{ width: `${pct(nativeCost)}%` }} />
        <span className="acp" style={{ width: `${pct(acpCost)}%` }} />
      </div>
    </section>
  );
}
