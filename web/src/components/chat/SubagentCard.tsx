import { useState, type ReactNode } from "react";
import { BotIcon, ChevronRightIcon } from "../../brand/Icons";
import { Collapse } from "../ui";
import { StatusDot, type ToolStatus } from "./ToolCard";
import type { Key, T } from "../../i18n";

const PROFILE: Record<string, Key> = { explorer: "subagent.explorer", researcher: "subagent.researcher", reviewer: "subagent.reviewer" };

/** `codex:/root/license_update_research` → `license_update_research`. */
export function codexAgentName(p: string) {
  const path = p.slice("codex:".length);
  return path.replace(/^\/root\//, "") || path || "agent";
}

export function profileLabel(t: T, p: string) {
  // `spawn_acp_subagent` (#118) relays its events as `acp:<agent name>`.
  if (p.startsWith("acp:")) return t("acp.subagent", { name: p.slice(4) });
  // Codex's own subagents (#181) as `codex:<agent path>`.
  if (p.startsWith("codex:")) return t("acp.subagent.codex", { name: codexAgentName(p) });
  return PROFILE[p] ? t(PROFILE[p]) : p.replace(/^preset:/, "");
}

export type RowState = "running" | "waiting" | "done" | "error";

const DOT: Record<RowState, ToolStatus> = { running: "running", waiting: "pending", done: "ok", error: "error" };

/**
 * A timeline row that unfolds into a panel: icon, title, one-line subject on the left; status,
 * tabular meta and quiet actions on the right. Used for subagents and delegated skills.
 */
export function RowCard({
  state,
  title,
  subject,
  meta,
  actions,
  icon,
  children,
}: {
  state: RowState;
  title: string;
  subject?: string;
  meta?: ReactNode;
  actions?: ReactNode;
  icon?: ReactNode;
  children?: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const expandable = children != null;
  const tone = DOT[state];
  return (
    <section className={`tl ${tone} ${open ? "open" : ""}`}>
      <div
        className="tl-row"
        role={expandable ? "button" : undefined}
        tabIndex={expandable ? 0 : undefined}
        aria-expanded={expandable ? open : undefined}
        onClick={() => expandable && setOpen(!open)}
        onKeyDown={(e) => expandable && (e.key === "Enter" || e.key === " ") && (e.preventDefault(), setOpen(!open))}
      >
        <span className="tl-icon">{icon ?? <BotIcon size={14} />}</span>
        <span className="tl-name">{title}</span>
        {subject && <span className="tl-hint">{subject}</span>}
        <span className="tl-end">
          {meta && <span className="tl-ms">{meta}</span>}
          {actions && (
            <span className="tl-actions" onClick={(e) => e.stopPropagation()}>
              {actions}
            </span>
          )}
          <StatusDot state={tone} />
          {expandable && (
            <span className="tl-chev">
              <ChevronRightIcon size={14} />
            </span>
          )}
        </span>
      </div>
      {expandable && (
        <Collapse open={open}>
          <div className="tl-panel">
            <div className="tl-body">{children}</div>
          </div>
        </Collapse>
      )}
    </section>
  );
}

