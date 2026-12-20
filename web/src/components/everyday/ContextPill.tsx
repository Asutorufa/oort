import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useEffect, useRef, useState } from "react";
import type { SessionDetail } from "../../api/types";
import { useI18n } from "../../i18n";
import { popover, tap } from "../../lib/motion";

const R = 5.5;
const C = 2 * Math.PI * R;

/**
 * Quiet context-usage ring for Everyday mode's chat header: shows how full the context window
 * is at a glance, reveals exact tokens / cache hit rate on hover, and toggles the Inspector.
 */
export function ContextPill({
  detail,
  open,
  onToggle,
}: {
  detail: SessionDetail;
  open: boolean;
  onToggle: () => void;
}) {
  const { t, fmt } = useI18n();
  const reduced = useReducedMotion() ?? false;
  const [hovered, setHovered] = useState(false);
  const hideTimer = useRef<number | null>(null);
  useEffect(() => () => { if (hideTimer.current != null) window.clearTimeout(hideTimer.current); }, []);

  const { context, context_breakdown: breakdown, usage } = detail;
  const max = context.max_tokens;
  if (!max || max <= 0) return null;

  const used = context.tokens ?? breakdown?.used_tokens ?? 0;
  const estimated = context.tokens == null && breakdown != null;
  const ratio = Math.max(0, Math.min(1, used / max));
  const pct = Math.round(ratio * 100);
  const tone = ratio >= 0.9 ? "danger" : ratio >= 0.75 ? "warn" : "";
  const dashOffset = C * (1 - ratio);
  const thresholdPct = Math.max(0, Math.min(100, (context.compaction_threshold / max) * 100));
  const hasPrompt = usage.total.prompt_tokens > 0;

  const show = () => {
    if (hideTimer.current != null) {
      window.clearTimeout(hideTimer.current);
      hideTimer.current = null;
    }
    setHovered(true);
  };
  const hide = () => {
    if (hideTimer.current != null) window.clearTimeout(hideTimer.current);
    hideTimer.current = window.setTimeout(() => setHovered(false), 120);
  };

  return (
    <div className="ev-ctx-wrap" onMouseEnter={show} onMouseLeave={hide} onFocus={show} onBlur={hide}>
      <motion.button
        type="button"
        whileTap={tap}
        className={`btn ghost small ev-ctx-pill ${tone} ${open ? "on" : ""}`}
        aria-pressed={open}
        aria-label={`${t("debug.context")} ${pct}% · ${t("chat.inspector")}`}
        onClick={() => {
          setHovered(false);
          onToggle();
        }}
      >
        <svg className="ev-ctx-ring" width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
          <circle className="ev-ctx-track" cx="7" cy="7" r={R} fill="none" strokeWidth="1.6" />
          <circle
            className="ev-ctx-arc"
            cx="7"
            cy="7"
            r={R}
            fill="none"
            strokeWidth="1.6"
            strokeDasharray={C}
            strokeDashoffset={dashOffset}
            strokeLinecap="round"
            transform="rotate(-90 7 7)"
          />
        </svg>
        <span className="tabular">{pct}%</span>
      </motion.button>
      <AnimatePresence>
        {hovered && (
          <motion.div
            className="ev-ctx-card"
            role="tooltip"
            variants={popover("top")}
            initial={reduced ? false : "hidden"}
            animate="shown"
            exit={reduced ? undefined : "exit"}
          >
            <div className="ev-ctx-row">
              <span className="ev-ctx-label">{t("debug.context")}</span>
              <span className="ev-ctx-val tabular">
                {estimated ? "≈ " : ""}
                {fmt.number(used)} / {fmt.number(max)}
              </span>
            </div>
            <div className="ev-ctx-bar">
              <span className={`ev-ctx-fill ${tone}`} style={{ width: `${pct}%` }} />
              {thresholdPct > 0 && thresholdPct < 100 && <span className="ev-ctx-mark" style={{ left: `${thresholdPct}%` }} />}
            </div>
            <div className="ev-ctx-meta">
              {hasPrompt && (
                <span>
                  {t("insp.cache")}: <b className="tabular">{fmt.percent(usage.cache_hit_rate)}</b>
                </span>
              )}
              <span>{t("debug.compactAt", { at: fmt.number(context.compaction_threshold) })}</span>
            </div>
            <div className="ev-ctx-hint">{t("chat.inspectorHint")}</div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
