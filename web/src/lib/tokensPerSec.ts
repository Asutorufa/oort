import type { TurnUsage } from "../api/types";

/**
 * Output generation speed (tokens/second) for a completed LLM call.
 *
 * Uses the decode span (`latency_ms - ttft_ms`) when `ttft_ms` is present and strictly smaller
 * than `latency_ms`; otherwise falls back to `latency_ms`. Returns `null` when timing or output
 * token count is missing.
 */
export function turnTokensPerSec(
  turn: Pick<TurnUsage, "output_tokens" | "ttft_ms" | "latency_ms"> | null | undefined,
): number | null {
  if (!turn || turn.output_tokens <= 0 || turn.latency_ms == null || turn.latency_ms <= 0) return null;
  const decodeMs = turn.ttft_ms != null && turn.latency_ms > turn.ttft_ms ? turn.latency_ms - turn.ttft_ms : turn.latency_ms;
  if (decodeMs <= 0) return null;
  return turn.output_tokens / (decodeMs / 1000);
}

/** Rough token estimate matching `crates/agent/src/breakdown.rs` (for live streaming display). */
export function estimateTokens(text: string): number {
  let quarters = 0;
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (c < 128) quarters += 1;
    else if (
      (c >= 0x1100 && c <= 0x11ff) ||
      (c >= 0x2e80 && c <= 0x9fff) ||
      (c >= 0xac00 && c <= 0xd7af) ||
      (c >= 0xf900 && c <= 0xfaff) ||
      (c >= 0xff00 && c <= 0xffef)
    ) {
      quarters += 4;
    } else {
      quarters += 2;
    }
  }
  return Math.ceil(quarters / 4);
}

/** Estimated live generation speed for an in-flight streaming step. */
export function liveStepTokensPerSec(
  step:
    | {
        firstDeltaAt: number | null;
        lastDeltaAt: number | null;
        thinking: string;
        text: string;
        drafts: { args: string }[];
      }
    | null
    | undefined,
): number | null {
  if (!step || step.firstDeltaAt == null || step.lastDeltaAt == null) return null;
  const elapsedMs = step.lastDeltaAt - step.firstDeltaAt;
  if (elapsedMs < 200) return null;
  let tokens = estimateTokens(step.thinking) + estimateTokens(step.text);
  for (const d of step.drafts) tokens += estimateTokens(d.args);
  if (tokens <= 0) return null;
  return tokens / (elapsedMs / 1000);
}

/** Formats a tokens/second value compactly (`140` when >= 100, `42.5` otherwise). */
export function formatTpsNumber(tps: number, formatNumber: (n: number, opts?: Intl.NumberFormatOptions) => string): string {
  return tps >= 100 ? formatNumber(Math.round(tps)) : formatNumber(tps, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
}
