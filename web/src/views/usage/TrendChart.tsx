import type { DayUsage } from "../../api/analytics";
import { useT, type Key } from "../../i18n";
import { ChartTooltip, useChartTip } from "./ChartTooltip";
import { parseDay, tokens } from "./format";

/** Stacked from the baseline up. */
const LAYERS: { id: "cached" | "input" | "output"; label: Key; of: (d: DayUsage) => number }[] = [
  { id: "cached", label: "usage.layer.cached", of: (d) => d.cached_tokens },
  { id: "input", label: "usage.layer.input", of: (d) => d.input_tokens },
  { id: "output", label: "usage.layer.output", of: (d) => d.output_tokens + d.thinking_tokens },
];

/** Token composition of the last 14 days. */
export function TrendChart({ days }: { days: DayUsage[] }) {
  const t = useT();
  const { tip, mark, area } = useChartTip();
  const hovered = tip && days.find((d) => d.date === tip.id);
  const max = Math.max(0, ...days.map((d) => d.total_tokens));
  const detail = (d: DayUsage) => `${d.date} · ${LAYERS.map((l) => `${t(l.label)} ${tokens(l.of(d))}`).join(" · ")}`;

  return (
    <section className="u-card" aria-label={t("usage.trend.title")}>
      <header className="u-card-head">
        <h2>{t("usage.trend.title")}</h2>
        <ul className="u-legend">
          {LAYERS.map((l) => (
            <li key={l.id}>
              <i className={`u-swatch ${l.id}`} />
              {t(l.label)}
            </li>
          ))}
        </ul>
      </header>
      <div className="u-trend-max">{tokens(max)}</div>
      <div className="u-trend" {...area}>
        {days.map((d, i) => (
          <div key={d.date} className="u-trend-col" role="img" aria-label={detail(d)} {...mark(d.date)}>
            <div className="u-trend-plot">
              {LAYERS.map(
                (l) => l.of(d) > 0 && <span key={l.id} className={`u-bar ${l.id}`} style={{ height: `${(l.of(d) / max) * 100}%` }} />,
              )}
            </div>
            {/* Every other label, always including today. */}
            <span className="u-trend-label">{(days.length - 1 - i) % 2 === 0 ? `${parseDay(d.date).getMonth() + 1}/${parseDay(d.date).getDate()}` : ""}</span>
          </div>
        ))}
      </div>
      {tip && hovered && (
        <ChartTooltip anchor={tip.anchor}>
          <div className="u-tip-head">
            <span className="u-tip-title">{hovered.date}</span>
            <span className="u-tip-sub">{tokens(hovered.total_tokens)}</span>
          </div>
          <dl>
            {/* Top of the stack first, as the bar reads. */}
            {[...LAYERS].reverse().map((l) => (
              <div key={l.id}>
                <dt>
                  <i className={`u-swatch ${l.id}`} />
                  {t(l.label)}
                </dt>
                <dd>{tokens(l.of(hovered))}</dd>
              </div>
            ))}
            <div className="u-tip-total">
              <dt>{t("usage.total")}</dt>
              <dd>{tokens(hovered.total_tokens)}</dd>
            </div>
          </dl>
        </ChartTooltip>
      )}
    </section>
  );
}
