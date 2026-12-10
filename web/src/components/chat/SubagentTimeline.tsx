import { useEffect, useState } from "react";
import type { ToolCall, ToolResult } from "../../api/types";
import { BotIcon, ChevronRightIcon } from "../../brand/Icons";
import type { SubagentLive } from "../../hooks/useSessionStream";
import { useI18n, type T } from "../../i18n";
import { Collapse } from "../ui";
import { Markdown } from "./LazyMarkdown";
import { codexAgentName, profileLabel, type RowState } from "./SubagentCard";
import { StatusDot, type ToolStatus } from "./ToolCard";

/**
 * Subagents as one inline step timeline (Stitch: Chat — Subagent Timeline & Trace (Redesign)):
 * a one-line summary header over a thin branch of one-line rows. A row unfolds into a quiet
 * summary on an accent line; "Trace ↗" opens the child session in the side pane.
 */

/** One delegated run, whatever started it (`spawn_subagent`, `spawn_acp_subagent`, Codex, a skill). */
export interface SubagentEntry {
  id: string;
  /** Who works on it: `Codex`, `Explore`, an ACP agent's name. */
  agent: string;
  task: string;
  live?: SubagentLive;
  result?: ToolResult;
  subSessionId?: string;
  /** Recorded duration of the call, for runs that have no live counters. */
  ms?: number;
}

/** Strips the trailer `spawn_subagent` appends to its report. */
function splitReport(content: string): string {
  const m = content.match(/\n\n\[subagent: ([^\]]+)\]\s*$/);
  return m ? content.slice(0, m.index) : content;
}

/** The short agent name a row starts with. */
export function agentName(t: T, profile: string): string {
  if (profile.startsWith("acp:")) return profile.slice(4);
  if (profile.startsWith("codex:")) return "Codex";
  return profileLabel(t, profile);
}

type Args = { task?: string; prompt?: string; profile?: string; agent?: string; tool?: string; subSessionId?: string };

/** Builds the timeline entry of a subagent-starting tool call. */
export function entryOfCall(
  t: T,
  call: ToolCall,
  live: SubagentLive | undefined,
  result: ToolResult | undefined,
  subSessionId: string | undefined,
  ms: number | undefined,
): SubagentEntry {
  const a = (call.arguments ?? {}) as Args;
  const base = { id: call.id, live, result, subSessionId: subSessionId ?? a.subSessionId, ms };
  if (call.name === "spawn_acp_subagent") return { ...base, agent: a.agent ?? "ACP", task: a.task ?? a.prompt ?? "" };
  if (call.name.startsWith("codex_subagent:")) {
    const tool = a.tool ?? call.name.slice("codex_subagent:".length);
    // A Codex child with a live session (#181) is named by its agent path.
    const path = live?.profile.startsWith("codex:") ? codexAgentName(live.profile) : a.agent;
    return { ...base, agent: "Codex", task: a.prompt?.trim() || path || tool };
  }
  return { ...base, agent: agentName(t, a.profile ?? "explorer"), task: a.task ?? a.prompt ?? "" };
}

const DOT: Record<RowState, ToolStatus> = { running: "running", waiting: "pending", done: "ok", error: "error" };

interface Run {
  state: RowState;
  elapsed: number | null;
  interrupted: boolean;
}

function runOf(e: SubagentEntry, now: number): Run {
  const running = !e.result && !!e.live && !e.live.done;
  const state: RowState = e.result ? (e.result.is_error ? "error" : "done") : running ? "running" : e.live?.done ? "done" : "waiting";
  const elapsed = e.live ? (running ? now : e.live.lastAt) - e.live.startedAt : (e.ms ?? null);
  return { state, elapsed, interrupted: !!e.result?.is_error && /interrupt|cancel/i.test(e.result.content) };
}

/** The group's state: any error wins, then any run still going, then waiting, then done. */
function overall(runs: Run[]): RowState {
  for (const s of ["error", "running", "waiting"] as const) if (runs.some((r) => r.state === s)) return s;
  return "done";
}

/** Ticks once a second while something runs, so elapsed times move. */
function useNow(active: boolean) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) return;
    const id = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [active]);
  return active ? Date.now() : now;
}

export function SubagentTimeline({ entries, tracing, onTrace }: { entries: SubagentEntry[]; tracing?: string | null; onTrace?: (id: string) => void }) {
  const { t, fmt } = useI18n();
  const [open, setOpen] = useState(true);
  const anyRunning = entries.some((e) => !e.result && !!e.live && !e.live.done);
  const now = useNow(anyRunning);
  const runs = entries.map((e) => runOf(e, now));
  const state = overall(runs);
  const times = runs.map((r) => r.elapsed).filter((x): x is number => x != null);
  const total = times.length ? times.reduce((a, b) => a + b, 0) : null;
  const word = { done: t("subagentTl.done"), running: t("subagentTl.running"), waiting: t("subagentTl.waiting"), error: t("subagentTl.error") }[state];
  return (
    <section className={`sa-tl ${state}`}>
      <button type="button" className={`sa-tl-head ${open ? "open" : ""}`} aria-expanded={open} title={t("subagentTl.toggle")} onClick={() => setOpen((v) => !v)}>
        <span className={`sa-tl-dot ${DOT[state]}`} aria-hidden="true" />
        <span className="sa-tl-count">{t("subagentTl.count", { count: entries.length })}</span>
        <span className={`sa-pill ${state}`}>
          {word}
          {total != null && ` · ${fmt.ms(total)}`}
        </span>
        <span className="sa-chev" aria-hidden="true">
          <ChevronRightIcon size={14} />
        </span>
      </button>
      <Collapse open={open}>
        <div className="sa-tl-branch">
          {entries.map((e, i) => (
            <SubagentRow key={e.id} entry={e} run={runs[i]} tracing={tracing} onTrace={onTrace} />
          ))}
        </div>
      </Collapse>
    </section>
  );
}

function SubagentRow({ entry: e, run, tracing, onTrace }: { entry: SubagentEntry; run: Run; tracing?: string | null; onTrace?: (id: string) => void }) {
  const { t, fmt } = useI18n();
  const [open, setOpen] = useState(false);
  const sid = e.subSessionId ?? e.live?.subSessionId;
  const isTracing = !!sid && sid === tracing;
  const firstLine = e.task.split("\n").find((l) => l.trim())?.trim() ?? "";
  const doing =
    run.state === "running" ? (e.live?.currentTool ? t("subagent.running", { tool: e.live.currentTool.replace("__", " · ") }) : t("subagent.thinking")) : null;
  const report = e.result ? splitReport(e.result.content).trim() : "";
  const toggle = () => setOpen((v) => !v);
  return (
    <div className={`sa-row-wrap ${open ? "open" : ""}`}>
      <div
        className={`sa-row ${isTracing ? "tracing" : ""}`}
        role="button"
        tabIndex={0}
        aria-expanded={open}
        onClick={toggle}
        onKeyDown={(ev) => (ev.key === "Enter" || ev.key === " ") && (ev.preventDefault(), toggle())}
      >
        <span className="sa-row-icon" aria-hidden="true">
          <BotIcon size={15} />
        </span>
        <span className="sa-row-name" title={e.task}>
          {e.agent}
          {firstLine && ` · ${firstLine}`}
        </span>
        <span className="sa-row-end">
          {run.interrupted && <span className="sa-row-note">{t("subagent.interrupted")}</span>}
          {run.elapsed != null && <span className="sa-row-ms">{fmt.ms(run.elapsed)}</span>}
          <StatusDot state={DOT[run.state]} />
          {sid && onTrace && (
            <span className="sa-row-actions" onClick={(ev) => ev.stopPropagation()}>
              {isTracing ? (
                <span className="sa-tracing">{t("subagentTl.tracing")}</span>
              ) : (
                <button type="button" className="sa-trace" onClick={() => onTrace(sid)} title={t("subagent.traceHint")}>
                  {t("subagentTl.trace")}
                </button>
              )}
            </span>
          )}
          <span className="sa-chev" aria-hidden="true">
            <ChevronRightIcon size={14} />
          </span>
        </span>
      </div>
      <Collapse open={open}>
        <div className={`sa-detail ${run.state === "error" ? "error" : ""}`}>
          {doing && (
            <div className="sa-detail-live">
              <StatusDot state="running" />
              <span>{doing}</span>
            </div>
          )}
          {e.task.trim() && (
            <div className="sa-detail-line">
              <span className="sa-label">{t("subagentTl.task")}</span>
              <div className="sa-detail-md muted">
                <Markdown text={e.task} />
              </div>
            </div>
          )}
          {report && (
            <div className="sa-detail-line">
              <span className={`sa-label ${run.state === "error" ? "error" : "accent"}`}>{run.state === "error" ? t("subagentTl.error") : t("subagentTl.result")}</span>
              <div className="sa-detail-md">
                <Markdown text={report} />
              </div>
            </div>
          )}
        </div>
      </Collapse>
    </div>
  );
}
