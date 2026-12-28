import { useId } from "react";
import { Area, AreaChart, CartesianGrid, Line, LineChart, ResponsiveContainer, Tooltip, XAxis, YAxis } from "recharts";
import { currentLocale } from "../i18n";
import { token, useTheme } from "../theme/ThemeProvider";

export interface ChartSeries {
  name: string;
  points: { x: string; y: number }[];
}

/** An area or line chart; colors follow the active theme. */
export default function Chart({ series, kind, animate }: { series: ChartSeries[]; kind: "area" | "line"; animate: boolean }) {
  const { theme, mode } = useTheme();
  const gradId = useId().replace(/[^a-zA-Z0-9]/g, "");
  // Recharts needs concrete colors; re-read the tokens when the theme changes.
  const c = { theme, mode, c1: token("--chart-1", mode, theme), c2: token("--chart-2", mode, theme), grid: token("--grid", mode, theme), muted: token("--muted", mode, theme) };
  const colors = [c.c1, c.c2, token("--orbit-dot", mode, theme)];
  const xs = Array.from(new Set(series.flatMap((s) => s.points.map((p) => p.x))));
  // Keys by position: a series name may contain dots, which recharts reads as a path.
  const byX = series.map((s) => new Map(s.points.map((p) => [p.x, p.y])));
  const rows = xs.map((x) => Object.fromEntries([["x", x], ...byX.map((m, i) => [`s${i}`, m.get(x) ?? null])]));
  const Kind = kind === "line" ? LineChart : AreaChart;
  const compact = new Intl.NumberFormat(currentLocale(), { notation: "compact" });

  return (
    <div className="chart">
      {series.length > 1 && (
        <ul className="chart-legend">
          {series.map((s, i) => (
            <li key={i}>
              <span style={{ background: colors[i % 3] }} />
              {s.name}
            </li>
          ))}
        </ul>
      )}
      <ResponsiveContainer width="100%" height={200}>
        <Kind data={rows} margin={{ top: 8, right: 8, bottom: 0, left: -16 }}>
          <defs>
            {series.map((_, i) => (
              <linearGradient key={i} id={`${gradId}-${i}`} x1="0" y1="0" x2="0" y2="1">
                <stop offset="0%" stopColor={colors[i % 3]} stopOpacity={0.28} />
                <stop offset="100%" stopColor={colors[i % 3]} stopOpacity={0} />
              </linearGradient>
            ))}
          </defs>
          <CartesianGrid stroke={c.grid} vertical={false} />
          <XAxis dataKey="x" tick={{ fill: c.muted, fontSize: 11 }} axisLine={false} tickLine={false} />
          <YAxis tick={{ fill: c.muted, fontSize: 11 }} axisLine={false} tickLine={false} domain={["auto", "auto"]} tickFormatter={(v: number) => compact.format(v)} />
          <Tooltip
            contentStyle={{
              background: token("--bg-elevated", mode, theme) || token("--bg-surface", mode, theme),
              border: `1px solid ${token("--border-default", mode, theme) || token("--border", mode, theme)}`,
              borderRadius: 10,
              fontSize: 12,
            }}
            formatter={(v) => (typeof v === "number" ? new Intl.NumberFormat(currentLocale(), { maximumFractionDigits: 2 }).format(v) : v)}
          />
          {series.map((s, i) =>
            kind === "line" ? (
              <Line key={i} type="monotone" dataKey={`s${i}`} name={s.name} stroke={colors[i % 3]} strokeWidth={2} dot={false} isAnimationActive={animate} />
            ) : (
              <Area key={i} type="monotone" dataKey={`s${i}`} name={s.name} stroke={colors[i % 3]} strokeWidth={2} fill={`url(#${gradId}-${i})`} isAnimationActive={animate} />
            ),
          )}
        </Kind>
      </ResponsiveContainer>
    </div>
  );
}
