import { useState, type CSSProperties } from "react";
import type { DayUsage } from "../../api/analytics";
import { Rolling, SegmentedControl, SlideSwap } from "../../components/ui";
import { useI18n } from "../../i18n";
import { ChartTooltip, useChartTip } from "./ChartTooltip";
import { parseDay, shiftMonth, tokens, usd } from "./format";

type Metric = "cost" | "tokens" | "turns";
type Mode = "daily" | "month";

const METRICS: Metric[] = ["cost", "tokens", "turns"];
const MODES: Mode[] = ["daily", "month"];

/** Months in a row, to tell which of two comes later. */
const monthIndex = (month: string) => Number(month.slice(0, 4)) * 12 + Number(month.slice(5, 7));

const WEEKS = 20;

const value = (d: DayUsage, m: Metric) => (m === "cost" ? d.cost_usd : m === "tokens" ? d.total_tokens : d.turns);

/** 0 (nothing) to 4 (close to the busiest day shown). */
const level = (v: number, max: number) => (v <= 0 || max <= 0 ? 0 : Math.min(4, Math.max(1, Math.ceil((v / max) * 4))));

const short = (v: number, m: Metric) => (m === "cost" ? usd(v) : m === "tokens" ? tokens(v) : String(v));

/** Monday = 0. */
const weekday = (date: string) => (parseDay(date).getDay() + 6) % 7;

export function Heatmap({
  days,
  calendar,
  month,
  currentMonth,
  onMonth,
}: {
  days: DayUsage[];
  calendar: DayUsage[];
  month: string;
  currentMonth: string;
  onMonth: (month: string) => void;
}) {
  const { t, fmt } = useI18n();
  const [metric, setMetric] = useState<Metric>("cost");
  const [mode, setMode] = useState<Mode>("daily");
  const { tip, hide, mark, area } = useChartTip();

  // 20 columns of Monday-first weeks, the current week last (its future days stay absent).
  const today = days[days.length - 1];
  const shown = today ? days.slice(-((WEEKS - 1) * 7 + weekday(today.date) + 1)) : [];
  const cells = mode === "daily" ? shown : calendar;
  const max = Math.max(0, ...cells.map((d) => value(d, metric)));
  /** The month `calendar` belongs to; `month` is ahead of it until its figures arrive. */
  const shownMonth = calendar[0]?.date.slice(0, 7) ?? month;
  const hovered = tip && cells.find((d) => d.date === tip.id);
  const rows = (d: DayUsage): { id: Metric; text: string }[] => [
    { id: "cost", text: usd(d.cost_usd) },
    { id: "tokens", text: tokens(d.total_tokens) },
    { id: "turns", text: String(d.turns) },
  ];

  const detail = (d: DayUsage) =>
    `${d.date} · ${usd(d.cost_usd)} · ${tokens(d.total_tokens)} tok · ${t("usage.turnsCount", { count: d.turns })}${
      d.cache_saved_usd > 0 ? ` ${t("usage.heat.saved", { amount: usd(d.cache_saved_usd) })}` : ""
    }`;

  const monday = new Date(2024, 0, 1); // a Monday
  const weekdays = Array.from({ length: 7 }, (_, i) =>
    fmt.date(new Date(monday.getTime() + i * 86_400_000).getTime(), { weekday: "short" }),
  );

  return (
    <section className="u-card u-activity" aria-label={t("usage.heat.title")}>
      <header className="u-card-head">
        <h2>{t("usage.heat.title")}</h2>
        <SegmentedControl<Metric>
          size="sm"
          ariaLabel={t("usage.metric")}
          value={metric}
          onChange={setMetric}
          options={METRICS.map((m) => ({ value: m, label: t(`usage.metric.${m}`) }))}
        />
        <SegmentedControl<Mode>
          size="sm"
          ariaLabel={t("usage.view")}
          value={mode}
          onChange={(m) => {
            setMode(m);
            hide();
          }}
          options={MODES.map((m) => ({ value: m, label: t(`usage.view.${m}`) }))}
        />
      </header>

      <SlideSwap id={mode} at={MODES.indexOf(mode)}>
        {mode === "daily" ? (
          <div className="u-heat" {...area}>
            <div className="u-heat-days" aria-hidden="true">
              {weekdays.map((w, i) => (
                <span key={w}>{i % 2 === 0 ? w : ""}</span>
              ))}
            </div>
            <div className="u-heat-grid">
              {shown.map((d, i) => (
                <span key={d.date} role="img" aria-label={detail(d)} className={`u-cell l${level(value(d, metric), max)}`} style={{ "--week": Math.floor(i / 7) } as CSSProperties} {...mark(d.date)} />
              ))}
            </div>
          </div>
        ) : (
          <div {...area}>
            <div className="u-cal-nav">
              <button type="button" className="btn ghost small" onClick={() => onMonth(shiftMonth(month, -1))} aria-label={t("usage.month.prev")}>
                ‹
              </button>
              <Rolling className="u-cal-month" text={fmt.date(parseDay(`${month}-01`).getTime(), { year: "numeric", month: "long" })} at={monthIndex(month)} />
              <button
                type="button"
                className="btn ghost small"
                disabled={month >= currentMonth}
                onClick={() => onMonth(shiftMonth(month, 1))}
                aria-label={t("usage.month.next")}
              >
                ›
              </button>
            </div>
            <SlideSwap id={shownMonth} at={monthIndex(shownMonth)} className={shownMonth === month ? "" : "is-waiting"}>
              <div className="u-cal">
                {weekdays.map((w) => (
                  <span key={w} className="u-cal-weekday">
                    {w}
                  </span>
                ))}
                {calendar[0] && Array.from({ length: weekday(calendar[0].date) }, (_, i) => <span key={`pad-${i}`} />)}
                {calendar.map((d) => {
                  const v = value(d, metric);
                  return (
                    <span key={d.date} role="img" aria-label={detail(d)} className={`u-cal-cell l${level(v, max)}`} {...mark(d.date)}>
                      <span className="u-cal-date">{parseDay(d.date).getDate()}</span>
                      {/* Not `Rolling`: that would be a month of springs and measurements at once. */}
                      <span key={metric} className="u-cal-value">
                        {v > 0 ? short(v, metric) : ""}
                      </span>
                    </span>
                  );
                })}
              </div>
            </SlideSwap>
          </div>
        )}
      </SlideSwap>

      {tip && hovered && (
        <ChartTooltip anchor={tip.anchor}>
          <div className="u-tip-title">{hovered.date}</div>
          <dl>
            {rows(hovered).map((r) => (
              <div key={r.id} className={r.id === metric ? "is-current" : undefined}>
                <dt>{t(`usage.metric.${r.id}`)}</dt>
                <dd>{r.text}</dd>
              </div>
            ))}
            {hovered.cache_saved_usd > 0 && (
              <div>
                <dt>{t("usage.kpi.saved")}</dt>
                <dd>{usd(hovered.cache_saved_usd)}</dd>
              </div>
            )}
          </dl>
        </ChartTooltip>
      )}

      <div className="u-scale">
        <span>{t("usage.less")}</span>
        {[0, 1, 2, 3, 4].map((l) => (
          <i key={l} className={`u-swatch l${l}`} />
        ))}
        <span>{t("usage.more")}</span>
      </div>
    </section>
  );
}
