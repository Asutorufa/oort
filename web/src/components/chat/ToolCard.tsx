import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { ChevronRightIcon } from "../../brand/Icons";
import { useT, type Key } from "../../i18n";
import { JsonView } from "../common";
import { Collapse } from "../ui";
import { AnsiOutput } from "./AnsiOutput";

export type ToolStatus = "ok" | "error" | "running" | "pending";

const STATUS: Record<ToolStatus, Key> = {
  ok: "thread.toolDone",
  error: "common.error",
  running: "thread.toolRunning",
  pending: "thread.toolPending",
};

/** The default status mark: a small colored dot (pulsing while running). */
export function StatusDot({ state }: { state: ToolStatus }) {
  const t = useT();
  return <span className={`tl-dot ${state}`} role="img" aria-label={t(STATUS[state])} title={t(STATUS[state])} />;
}

/** Output that follows new text until the reader scrolls up. */
export function FollowOutput({ text }: { text: string }) {
  const ref = useRef<HTMLPreElement>(null);
  const follow = useRef(true);
  useLayoutEffect(() => {
    const el = ref.current;
    if (el && follow.current) el.scrollTop = el.scrollHeight;
  }, [text]);
  const onScroll = () => {
    const el = ref.current;
    if (el) follow.current = el.scrollHeight - el.scrollTop - el.clientHeight < 8;
  };
  return <AnsiOutput ref={ref} className="tl-out tl-scroll" text={text} onScroll={onScroll} />;
}

/**
 * One tool call as a quiet timeline row — icon, name, hint, status, duration — that unfolds into
 * a single output panel with a context bar and a Raw JSON toggle (Stitch "Redesigned Tool Call
 * Timeline & Expanded Output").
 */
export function ToolCard({
  state,
  icon,
  name,
  hint,
  meta,
  liveOutput,
  badge,
  status,
  context,
  action,
  footer,
  raw,
  defaultOpen,
  children,
}: {
  state: ToolStatus;
  icon: ReactNode;
  name: string;
  hint?: ReactNode;
  /** Duration, when known. */
  meta?: string;
  /** Live streaming stdout/stderr while the tool is running; opens the panel. */
  liveOutput?: string;
  /** Extra marks after the hint (sandbox, ×N, pills). */
  badge?: ReactNode;
  /** Replaces the status dot (e.g. an `exit 1` badge). */
  status?: ReactNode;
  /** Left side of the panel's context bar (`key: value` pairs, cwd, …). */
  context?: ReactNode;
  /** Buttons on the right of the context bar. */
  action?: ReactNode;
  /** Below the panel body (notes, "show full output"). */
  footer?: ReactNode;
  /** Shown instead of the body by the Raw JSON toggle; omitted hides the toggle. */
  raw?: unknown;
  defaultOpen?: boolean;
  children?: ReactNode;
}) {
  const t = useT();
  const [choice, setChoice] = useState<boolean | null>(null);
  const [showRaw, setShowRaw] = useState(false);
  const live = state === "running" && !!liveOutput;
  const open = choice ?? (live || !!defaultOpen);
  const hasHead = live || context != null || action != null || raw !== undefined;
  return (
    <div className={`tl ${state} ${open ? "open" : ""}`}>
      <button type="button" className="tl-row" aria-expanded={open} onClick={() => setChoice(!open)}>
        <span className="tl-icon">{icon}</span>
        <span className="tl-name">{name}</span>
        {badge}
        {hint != null && hint !== "" && <span className="tl-hint">{hint}</span>}
        <span className="tl-end">
          {status ?? <StatusDot state={state} />}
          {meta && <span className="tl-ms">{meta}</span>}
          <span className="tl-chev">
            <ChevronRightIcon size={14} />
          </span>
        </span>
      </button>
      <Collapse open={open}>
        <div className="tl-panel">
          {hasHead && (
            <div className="tl-panel-head">
              <span className="tl-ctx">
                {live ? (
                  <>
                    <span className="pulse" />
                    {t("thread.liveOutput")}
                  </>
                ) : (
                  context
                )}
              </span>
              <span className="tl-actions">
                {action}
                {raw !== undefined && (
                  <button type="button" className="tl-btn quiet" aria-pressed={showRaw} onClick={() => setShowRaw(!showRaw)}>
                    {showRaw ? t("cmd.formatted") : t("cmd.raw")}
                  </button>
                )}
              </span>
            </div>
          )}
          {showRaw ? <JsonView className="tl-raw" value={raw} /> : live ? <FollowOutput text={liveOutput ?? ""} /> : children}
          {footer}
        </div>
      </Collapse>
    </div>
  );
}

/** `key: value` in the panel's context bar. */
export function Kv({ k, v, tone }: { k: string; v: ReactNode; tone?: "accent" | "danger" }) {
  return (
    <span className="tl-kv">
      {k}: <span className={`tl-kv-v ${tone ?? ""}`}>{v}</span>
    </span>
  );
}
