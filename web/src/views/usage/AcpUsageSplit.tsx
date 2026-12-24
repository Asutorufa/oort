/** Native Oort usage next to what external ACP agents reported (#126, #144): spend, tokens and
 * turns. Shown once any ACP agent booked usage (`vendor: "acp"` rows of the model table),
 * tokens or cost; an agent that reports tokens but no cost (a subscription plan) reads as
 * unmetered rather than as free. */
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import type { ModelUsage } from "../../api/analytics";
import { SlideSwap } from "../../components/ui";
import { useT } from "../../i18n";
import { foldingCard } from "../../lib/motion";
import { tokens, usd } from "./format";

/** The gap of `.usage`. */
const GAP = 20;

const tokenSum = (ms: ModelUsage[]) =>
  ms.reduce((n, m) => n + m.input_tokens + m.cached_tokens + m.output_tokens + m.thinking_tokens, 0);
const costSum = (ms: ModelUsage[]) => ms.reduce((n, m) => n + m.cost_usd, 0);
const callCount = (ms: ModelUsage[]) => ms.reduce((n, m) => n + m.calls, 0);

interface Props {
  models: ModelUsage[];
  slide: { id: string; at: number };
}

/** Folds away for a period in which no agent booked anything. */
export function AcpUsageSplit(props: Props) {
  const reduced = !!useReducedMotion();
  return (
    <AnimatePresence initial={false}>
      {props.models.some((m) => m.vendor === "acp") && (
        <motion.div key="acp" variants={foldingCard(GAP, reduced)} initial="closed" animate="open" exit="closed">
          <Split {...props} />
        </motion.div>
      )}
    </AnimatePresence>
  );
}

function Split({ models, slide }: Props) {
  const t = useT();
  const acp = models.filter((m) => m.vendor === "acp");
  const native = models.filter((m) => m.vendor !== "acp");
  const acpCost = costSum(acp);
  const nativeCost = costSum(native);
  const total = acpCost + nativeCost;
  const pct = (n: number) => (total > 0 ? Math.round((n / total) * 100) : 0);
  const acpTokens = tokenSum(acp);
  const unmetered = acp.filter((m) => m.cost_usd === 0 && m.calls > 0);
  const tile = (label: string, cost: number, lines: string[], hint?: string) => (
    <div className="u-acp-tile">
      <span className="u-acp-label">{label}</span>
      <b className="mono">{usd(cost)}</b>
      {lines.map((l) => (
        <span key={l} className="u-acp-sub" title={l}>
          {l}
        </span>
      ))}
      {hint && (
        <span className="u-acp-sub u-acp-hint" title={hint}>
          {hint}
        </span>
      )}
    </div>
  );
  return (
    <section className="u-card" aria-label={t("acp3.usage.title")}>
      <header className="u-card-head">
        <h2>{t("acp3.usage.title")}</h2>
      </header>
      <SlideSwap {...slide}>
        <div className="u-acp-split">
          {tile(t("acp3.usage.native"), nativeCost, [
            t("acp3.usage.share", { pct: pct(nativeCost) }),
            `${t("acp3.usage.tokens", { n: tokens(tokenSum(native)) })} · ${t("acp3.usage.calls", { n: callCount(native) })}`,
          ])}
          {tile(
            t("acp3.usage.acp"),
            acpCost,
            [
              `${acp.map((m) => m.model).join(", ")} · ${t("acp3.usage.share", { pct: pct(acpCost) })}`,
              `${t("acp3.usage.tokens", { n: tokens(acpTokens) })} · ${t("acp3.usage.turns", {
                n: callCount(acp),
                chats: acp.reduce((n, m) => n + m.sessions, 0),
              })}`,
            ],
            unmetered.length > 0 ? `${t("acp3.usage.unmetered")} (${unmetered.map((m) => m.model).join(", ")})` : undefined,
          )}
        </div>
        <div className="u-acp-bar" role="presentation">
          <span style={{ width: `${pct(nativeCost)}%` }} />
          <span className="acp" style={{ width: `${pct(acpCost)}%` }} />
        </div>
      </SlideSwap>
    </section>
  );
}
