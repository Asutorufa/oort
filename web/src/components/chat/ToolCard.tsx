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
  return <AnsiOutput ref={ref} className="tl-out" text={text} onScroll={onScroll} />;
}

/**
 * One tool call as a quiet timeline row — icon, name, hint, status, duration — that unfolds into
 * borderless output on a thin left line, with text-link actions and a Raw JSON toggle under it
 * (Stitch "Redesigned Tool Call Timeline & Expanded Output").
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
  compact,
  children,
}: {
  state: ToolStatus;
  icon: ReactNode;
  name: string;
  hint?: ReactNode;
  /** Duration, when known. */
  meta?: string;
  /** Live streaming stdout/stderr while the tool is running; opens the output. */
  liveOutput?: string;
  /** Extra marks after the name (sandbox, ×N, pills). */
  badge?: ReactNode;
  /** Replaces the status dot (e.g. an `exit 1` badge). */
  status?: ReactNode;
  /** Quiet text at the end of the action line (cwd, sandbox driver). */
  context?: ReactNode;
  /** Text-link actions under the output. */
  action?: ReactNode;
  /** Between the output and the action line (notes, "show full output"). */
  footer?: ReactNode;
  /** Shown instead of the output by the Raw JSON toggle; omitted hides the toggle. */
  raw?: unknown;
  defaultOpen?: boolean;
  /** A sub-row of a `×N` run: only the hint and the duration. */
  compact?: boolean;
  children?: ReactNode;
}) {
  const t = useT();
  const [choice, setChoice] = useState<boolean | null>(null);
  const [showRaw, setShowRaw] = useState(false);
  const live = state === "running" && !!liveOutput;
  const open = choice ?? (live || !!defaultOpen);
  const links = action != null || raw !== undefined || context != null || live;
  return (
    <div className={`tl ${state} ${open ? "open" : ""} ${compact ? "compact" : ""}`}>
      <button type="button" className="tl-row" aria-expanded={open} onClick={() => setChoice(!open)}>
        {!compact && <span className="tl-icon">{icon}</span>}
        {!compact && <span className="tl-name">{name}</span>}
        {!compact && badge}
        {hint != null && hint !== "" ? (
          <span className="tl-hint">{hint}</span>
        ) : compact ? (
          <span className="tl-hint">{name}</span>
        ) : null}
        <span className="tl-end">
          {(!compact || state === "error" || state === "running") && (status ?? <StatusDot state={state} />)}
          {meta && <span className="tl-ms">{meta}</span>}
          {!compact && (
            <span className="tl-chev">
              <ChevronRightIcon size={14} />
            </span>
          )}
        </span>
      </button>
      <Collapse open={open}>
        <div className="tl-panel">
          {showRaw ? <JsonView className="tl-raw" value={raw} /> : live ? <FollowOutput text={liveOutput ?? ""} /> : children}
          {footer}
          {links && (
            <div className="tl-links">
              {live && (
                <span className="tl-live">
                  <span className="pulse" />
                  {t("thread.liveOutput")}
                </span>
              )}
              {action}
              {raw !== undefined && (
                <button type="button" className="tl-raw-btn" aria-pressed={showRaw} onClick={() => setShowRaw(!showRaw)}>
                  {showRaw ? t("cmd.formatted") : t("cmd.rawJson")}
                </button>
              )}
              {context != null && context !== "" && <span className="tl-ctx">{context}</span>}
            </div>
          )}
        </div>
      </Collapse>
    </div>
  );
}
