import { motion } from "motion/react";
import { lazy, Suspense } from "react";
import { currentLocale, translate } from "../i18n";
import { fade } from "../lib/motion";
import type { ChartSeries } from "./Chart";
import { evaluate, sampleSeries, type Vars } from "./expr";
import { formatValue, joinCurrency, type FormatSpec } from "./format";
import { isObj, list, str, type Obj } from "./spec";

// Charts pull in recharts: loaded on first use.
const Chart = lazy(() => import("./Chart"));

interface Kpi extends FormatSpec {
  label: string;
  value?: string | number;
  expr?: string;
  delta?: string | number;
}
interface RawSeries {
  name?: string;
  points?: unknown[];
  expr?: string;
  x?: Obj;
}

function normalizePoints(raw: unknown, fallbackLabels?: string[]): { x: string; y: number }[] {
  if (!Array.isArray(raw) || raw.length === 0) return [];

  // Format 1: flat alternating [x, y, x, y, ...] (e.g. ["11-01", 3950, "11-05", 3880])
  if (raw.length >= 2 && raw.length % 2 === 0 && typeof raw[0] === "string" && typeof raw[1] === "number") {
    const out: { x: string; y: number }[] = [];
    for (let i = 0; i < raw.length; i += 2) {
      const y = Number(raw[i + 1]);
      if (Number.isFinite(y)) out.push({ x: String(raw[i]), y });
    }
    if (out.length > 0) return out;
  }

  // Format 2: plain array of numbers [3950, 3880, ...]
  if (raw.every((item) => typeof item === "number" || (typeof item === "string" && item.trim() !== "" && Number.isFinite(Number(item))))) {
    return raw
      .map((item, i) => ({
        x: fallbackLabels?.[i] !== undefined ? String(fallbackLabels[i]) : String(i + 1),
        y: Number(item),
      }))
      .filter((p) => Number.isFinite(p.y));
  }

  // Format 3: array of [x, y] tuples or { x, y } / { label, value } objects
  const out: { x: string; y: number }[] = [];
  for (let i = 0; i < raw.length; i++) {
    const item = raw[i];
    if (Array.isArray(item) && item.length >= 2) {
      const y = Number(item[1]);
      if (Number.isFinite(y)) out.push({ x: String(item[0] ?? i + 1), y });
    } else if (isObj(item)) {
      const x = item.x ?? item.label ?? item.date ?? item.name ?? fallbackLabels?.[i] ?? i + 1;
      const y = Number(item.y ?? item.value ?? item.v);
      if (Number.isFinite(y)) out.push({ x: String(x), y });
    }
  }
  return out;
}

/** A recalculated figure settles in briefly, so the change is noticed. */
export function KpiValue({ text }: { text: string }) {
  return (
    <motion.span key={text} className="kpi-value" initial={{ opacity: 0.45, y: 2 }} animate={{ opacity: 1, y: 0 }} transition={fade}>
      {text}
    </motion.span>
  );
}

export const hasOutputs = (data: Obj) => list(data.kpis).length > 0 || list(data.series).length > 0;

/** KPI cards (max 3) and a chart, fixed or computed from the card's variables. */
export function Outputs({ data, vars, animate }: { data: Obj; vars: Vars; animate: boolean }) {
  const kpis = list<Kpi>(data.kpis, "label").slice(0, 3);
  const labels = Array.isArray(data.labels) ? data.labels.map(String) : Array.isArray(data.x) ? data.x.map(String) : undefined;
  const series: ChartSeries[] = list<RawSeries>(data.series)
    .map((s, i) => ({
      name: s.name || `Series ${i + 1}`,
      points:
        typeof s.expr === "string" && isObj(s.x)
          ? sampleSeries(s.expr, s.x, vars).map((p) => ({ x: String(p.x), y: p.y }))
          : normalizePoints(s.points, labels),
    }))
    .filter((s) => s.points.length > 0);

  return (
    <>
      {kpis.length > 0 && (
        <div className="kpis" aria-live="polite">
          {kpis.map((k, i) => {
            const delta = joinCurrency(str(k.delta));
            return (
              <div key={i} className="kpi">
                <span className="kpi-label">{k.label}</span>
                <KpiValue text={typeof k.expr === "string" ? formatValue(evaluate(k.expr, vars), k) : joinCurrency(str(k.value))} />
                {delta && <span className={`kpi-delta ${delta.startsWith("-") ? "down" : "up"}`}>{delta}</span>}
              </div>
            );
          })}
        </div>
      )}
      {series.length > 0 && (
        <Suspense fallback={<div className="chart chart-loading muted">{translate(currentLocale(), "widget.loadingChart")}</div>}>
          <Chart series={series} kind={data.kind === "line" ? "line" : "area"} animate={animate} />
        </Suspense>
      )}
    </>
  );
}
