import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { ChevronDown } from "../../brand/Icons";
import { useT, type Key } from "../../i18n";
import { Collapse } from "../ui";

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
  /** Always visible below the header (e.g. a blocked-by-sandbox notice). */
  footer?: ReactNode;
  children: ReactNode;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const liveRef = useRef<HTMLPreElement>(null);
  useLayoutEffect(() => {
    const el = liveRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [liveOutput]);
  return (
    <div className={`tool-card ${state} ${open ? "open" : ""}`}>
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
      {state === "running" && liveOutput && (
        <div className="tool-live-stream">
          <div className="tool-live-header">
            <span className="pulse" />
            <span>{t("thread.liveOutput")}</span>
          </div>
          <pre ref={liveRef} className="tool-live-pre">{liveOutput}</pre>
        </div>
      )}
      {footer}
      <Collapse open={open}>
        <div className="tool-detail">{children}</div>
      </Collapse>
    </div>
  );
}
