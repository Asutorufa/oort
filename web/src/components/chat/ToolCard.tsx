import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { ChevronDown } from "../../brand/Icons";
import { useT, type Key } from "../../i18n";
import { Collapse } from "../ui";
import { AnsiOutput } from "./AnsiOutput";

export type ToolStatus = "ok" | "error" | "running" | "pending";

const STATUS: Record<ToolStatus, Key> = {
  ok: "thread.toolDone",
  error: "common.error",
  running: "thread.toolRunning",
  pending: "thread.toolPending",
};

/** One tool call as a card: icon badge, name, status pill and a drawer with the details. */
export function ToolCard({
  state,
  icon,
  name,
  hint,
  meta,
  liveOutput,
  badge,
  action,
  footer,
  children,
}: {
  state: ToolStatus;
  icon: ReactNode;
  name: string;
  hint?: string;
  /** Duration or result count, when known. */
  meta?: string;
  /** Live streaming stdout/stderr while the tool is running. */
  liveOutput?: string;
  /** Extra status (e.g. the sandbox a command ran in), next to the status pill. */
  badge?: ReactNode;
  /** Optional interactive action (e.g. Open in Terminal) shown in the header bar. */
  action?: ReactNode;
  /** Always visible below the header (e.g. a blocked-by-sandbox notice). */
  footer?: ReactNode;
  children: ReactNode;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const liveRef = useRef<HTMLPreElement>(null);
  // Follows new output until the user pauses it (or scrolls up to read).
  const [paused, setPaused] = useState(false);
  const [liveCollapsed, setLiveCollapsed] = useState(false);
  useLayoutEffect(() => {
    const el = liveRef.current;
    if (el && !paused) el.scrollTop = el.scrollHeight;
  }, [liveOutput, paused]);
  const onLiveScroll = () => {
    const el = liveRef.current;
    if (!el) return;
    const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 8;
    if (!atBottom && !paused) setPaused(true);
  };
  return (
    <div className={`tool-card ${state} ${open ? "open" : ""}`}>
      <div className="tool-card-head-row">
        <button type="button" className="tool-card-head" aria-expanded={open} onClick={() => setOpen(!open)}>
          <span className="tool-card-icon">{icon}</span>
          <span className="tool-card-name">{name}</span>
          <span className="tool-card-hint">{hint}</span>
          {meta && <span className="tool-card-meta">{meta}</span>}
          {badge}
          <span className={`status-pill ${state}`}>{t(STATUS[state])}</span>
          <span className="tool-card-chev">
            <ChevronDown size={13} />
          </span>
        </button>
        {action && <div className="tool-card-action">{action}</div>}
      </div>
      {state === "running" && liveOutput && (
        <div className={`tool-live-stream ${liveCollapsed ? "collapsed" : ""}`}>
          <div className="tool-live-header">
            <span className="pulse" />
            <span>{t("thread.liveOutput")}</span>
            <span className="tool-live-badge">{t("thread.streaming")}</span>
            <span className="tool-live-actions">
              {!liveCollapsed && (
                <button type="button" className="tool-live-btn" aria-pressed={paused} onClick={() => setPaused((p) => !p)}>
                  {paused ? t("thread.resumeScroll") : t("thread.pauseScroll")}
                </button>
              )}
              <button type="button" className="tool-live-btn" aria-expanded={!liveCollapsed} onClick={() => setLiveCollapsed((c) => !c)}>
                {liveCollapsed ? t("thread.expandOutput") : t("thread.collapseOutput")}
              </button>
            </span>
          </div>
          {!liveCollapsed && <AnsiOutput ref={liveRef} className="tool-live-pre" text={liveOutput} onScroll={onLiveScroll} />}
        </div>
      )}
      {footer}
      <Collapse open={open}>
        <div className="tool-detail">{children}</div>
      </Collapse>
    </div>
  );
}
