import { useEffect, useState, type ReactNode } from "react";
import type { ToolResult } from "../../api/types";
import { BotIcon, ChevronRightIcon } from "../../brand/Icons";
import type { SubagentLive } from "../../hooks/useSessionStream";
import { Collapse } from "../ui";
import { Markdown } from "./LazyMarkdown";
import { StatusDot, type ToolStatus } from "./ToolCard";
import { useI18n, type Key, type T } from "../../i18n";

const PROFILE: Record<string, Key> = { explorer: "subagent.explorer", researcher: "subagent.researcher", reviewer: "subagent.reviewer" };

/** `codex:/root/license_update_research` → `license_update_research`. */
export function codexAgentName(p: string) {
  const path = p.slice("codex:".length);
  return path.replace(/^\/root\//, "") || path || "agent";
}

/** Subagents of an external agent (ACP or Codex): shown with the external-agent card. */
export function isExternalProfile(p: string) {
  return p.startsWith("acp:") || p.startsWith("codex:");
}

export function profileLabel(t: T, p: string) {
  // `spawn_acp_subagent` (#118) relays its events as `acp:<agent name>`.
  if (p.startsWith("acp:")) return t("acp.subagent", { name: p.slice(4) });
  // Codex's own subagents (#181) as `codex:<agent path>`.
  if (p.startsWith("codex:")) return t("acp.subagent.codex", { name: codexAgentName(p) });
  return PROFILE[p] ? t(PROFILE[p]) : p.replace(/^preset:/, "");
}

/** Strips the trailer `spawn_subagent` appends to its report. */
function splitReport(content: string): { body: string; meta: string | null } {
  const m = content.match(/\n\n\[subagent: ([^\]]+)\]\s*$/);
  return m ? { body: content.slice(0, m.index), meta: m[1] } : { body: content, meta: null };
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

/**
 * A delegated task: who works on it, what it is doing now and, once done, its report (shown when
 * the card is expanded). "トレース" opens the child session in the inspector.
 */
export function SubagentCard({
  task,
  profile,
  live,
  result,
  subSessionId,
  onTrace,
}: {
  task: string;
  profile: string;
  live?: SubagentLive;
  result?: ToolResult;
  subSessionId?: string;
  onTrace?: (id: string) => void;
}) {
  const [, tick] = useState(0);
  const { t, fmt } = useI18n();
  const running = !result && !!live && !live.done;
  useEffect(() => {
    if (!running) return;
    const t = window.setInterval(() => tick((n) => n + 1), 1000);
    return () => window.clearInterval(t);
  }, [running]);
  const interrupted = result?.is_error && /interrupt|cancel/i.test(result.content);
  const state: RowState = result ? (result.is_error ? "error" : "done") : running ? "running" : "waiting";
  const report = result ? splitReport(result.content) : null;
  const elapsed = live ? (running ? Date.now() : live.lastAt) - live.startedAt : null;
  const sid = subSessionId ?? live?.subSessionId;
  const firstLine = task.split("\n").find((l) => l.trim()) ?? task;
  const doing = running ? (live?.currentTool ? t("subagent.running", { tool: live.currentTool.replace("__", " · ") }) : t("subagent.thinking")) : null;

  const meta = (
    <>
      {interrupted ? t("subagent.interrupted") : result?.is_error ? t("common.error") : doing}
      {(interrupted || result?.is_error || doing) && live ? " · " : ""}
      {live ? `${t("subagent.turns", { count: live.turns })} · ${fmt.ms(elapsed)}` : !result ? t("subagent.waiting") : ""}
    </>
  );

  const isAcp = isExternalProfile(profile);
  const [acpOpen, setAcpOpen] = useState(false);

  if (isAcp) {
    const statusLabel =
      state === "running"
        ? t("acp.subagent.running")
        : state === "error"
          ? interrupted
            ? t("subagent.interrupted")
            : t("common.error")
          : state === "done"
            ? t("acp.subagent.done")
            : t("subagent.waiting");
    return (
      <section className={`acp-subagent-card ${state}`}>
        <div
          className="acp-subagent-head"
          role="button"
          tabIndex={0}
          aria-expanded={acpOpen}
          onClick={() => setAcpOpen((v) => !v)}
          onKeyDown={(e) => (e.key === "Enter" || e.key === " ") && (e.preventDefault(), setAcpOpen((v) => !v))}
        >
          <span className="acp-subagent-icon">
            <BotIcon size={16} />
          </span>
          <div className="acp-subagent-titles">
            <div className="acp-subagent-title-row">
              <span className="acp-subagent-title">{profileLabel(t, profile)}</span>
              <span className={`acp-subagent-status mono ${state}`}>{statusLabel}</span>
            </div>
            <span className="acp-subagent-sub">{firstLine}</span>
          </div>
          <div className="acp-subagent-end" onClick={(e) => e.stopPropagation()}>
            {live && (
              <span className="acp-subagent-time mono">
                {t("subagent.turns", { count: live.turns })} · {fmt.ms(elapsed)}
              </span>
            )}
            {sid && onTrace && (
              <button type="button" className="btn small" onClick={() => onTrace(sid)} title={t("subagent.traceHint")}>
                {t("subagent.trace")}
              </button>
            )}
            <span className={`acp-subagent-chev ${acpOpen ? "open" : ""}`} aria-hidden="true">
              <ChevronRightIcon size={14} />
            </span>
          </div>
        </div>
        {running && doing && (
          <div className="acp-subagent-live">
            <span className="acp-subagent-live-left">
              <StatusDot state="running" />
              <span className="ellipsis">{doing}</span>
            </span>
            <span className="acp-subagent-live-tag mono">streaming</span>
          </div>
        )}
        <Collapse open={acpOpen}>
          <div className="acp-subagent-body">
            <div className="rowcard-section">
              <div className="rowcard-label">{t("subagent.task")}</div>
              <div className="rowcard-task">{task}</div>
            </div>
            {report && (
              <div className="rowcard-section">
                <div className="rowcard-label">{result?.is_error ? t("common.error") : t("subagent.result")}</div>
                <Markdown text={report.body} />
              </div>
            )}
          </div>
        </Collapse>
      </section>
    );
  }

  return (
    <RowCard
      state={state}
      title={profileLabel(t, profile)}
      subject={firstLine}
      meta={meta}
      actions={
        sid && onTrace ? (
          <button type="button" className="tl-link" onClick={() => onTrace(sid)} title={t("subagent.traceHint")}>
            {t("subagent.trace")}
          </button>
        ) : undefined
      }
    >
      <div className="rowcard-section">
        <div className="rowcard-label">{t("subagent.task")}</div>
        <div className="rowcard-task">{task}</div>
      </div>
      {report && (
        <div className="rowcard-section">
          <div className="rowcard-label">{result?.is_error ? t("common.error") : t("subagent.result")}</div>
          <Markdown text={report.body} />
        </div>
      )}
    </RowCard>
  );
}
