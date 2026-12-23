import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { TerminalInfo, ToolCall, ToolResult } from "../../api/types";
import { BrainIcon, ChevronRightIcon, TerminalIcon } from "../../brand/Icons";
import type { ToolTimes } from "../../hooks/useSessionStream";
import { useI18n } from "../../i18n";
import { shownCall } from "../../lib/toolCall";
import { batchRuns } from "../../lib/toolSummary";
import { Collapse } from "../ui";
import type { ThinkingBlock, WorkBlock } from "./blocks";
import { CommandCard } from "./CommandCard";
import { HistoryToolCard, isHistoryTool } from "./HistoryToolCard";
import { StatusDot, type ToolStatus } from "./ToolCard";
import { batchHint, GenericToolCard, toolIcon } from "./ToolResultBody";

/** The user's explicit open / closed choices, by block id. Absent means "follow the default". */
export interface Folds {
  open: Record<string, boolean>;
  set: (id: string, open: boolean) => void;
}

export interface ToolState {
  sessionId: string;
  results: Map<string, ToolResult>;
  running: Set<string>;
  /** Call ids currently waiting for approval or user input on the server. */
  awaitingApproval?: Set<string>;
  /** Argument bytes written so far, for calls the model is still writing. */
  draftBytes?: Record<string, number>;
  times: ToolTimes;
  liveOutputs: Record<string, string>;
  onJumpToSeq?: (seq: number) => void;
  /** Sends a message to the agent (retry actions). */
  onPrompt?: (text: string) => Promise<void>;
  terminals?: TerminalInfo[];
  onOpenTerminal?: (termId: string) => void;
}

function useSeconds() {
  const { fmt } = useI18n();
  return (ms: number) => fmt.number(ms / 1000, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
}

/** Re-renders while something is being timed. */
function useNow(active: boolean) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!active) return;
    setNow(Date.now());
    const id = window.setInterval(() => setNow(Date.now()), 100);
    return () => window.clearInterval(id);
  }, [active]);
  return now;
}

function terminalIdForCall(call: ToolCall, result: ToolResult | undefined, list: TerminalInfo[] | undefined): string | null {
  const byCall = list?.find((x) => x.tool_call_id === call.id);
  if (byCall) return byCall.term_id;
  const content = result?.content ?? "";
  const m = content.match(/\[terminal ([^\]]+)\]/);
  if (m && m[1]) {
    if (!list || list.some((x) => x.term_id === m[1])) return m[1];
  }
  return null;
}

function ToolLine({ sessionId, call, result, running, awaitingApproval, draftBytes, ms, liveOutput, onJumpToSeq, onPrompt, terminals, onOpenTerminal, compact }: { compact?: boolean; sessionId: string; call: ToolCall; result?: ToolResult; running: boolean; awaitingApproval?: boolean; draftBytes?: number; ms?: number; liveOutput?: string; onJumpToSeq?: (seq: number) => void; onPrompt?: (text: string) => Promise<void>; terminals?: TerminalInfo[]; onOpenTerminal?: (termId: string) => void }) {
  const { t } = useI18n();
  if (isHistoryTool(call.name)) {
    return (
      <HistoryToolCard
        sessionId={sessionId}
        call={call}
        result={result}
        running={running}
        ms={ms}
        onJumpToSeq={onJumpToSeq}
        compact={compact}
      />
    );
  }
  const termId = terminalIdForCall(call, result, terminals);
  if (call.name === "run_command") {
    return (
      <CommandCard
        sessionId={sessionId}
        call={call}
        result={result}
        running={running}
        awaitingApproval={awaitingApproval}
        ms={ms}
        liveOutput={liveOutput}
        termId={termId}
        onOpenTerminal={onOpenTerminal}
        onPrompt={onPrompt}
        compact={compact}
      />
    );
  }
  const state: ToolStatus = result ? (result.is_error ? "error" : "ok") : running ? "running" : "pending";
  return (
    <GenericToolCard
      sessionId={sessionId}
      call={call}
      result={result}
      state={state}
      awaitingApproval={awaitingApproval}
      ms={ms}
      writtenBytes={result ? undefined : draftBytes}
      liveOutput={liveOutput}
      compact={compact}
      action={
        termId && onOpenTerminal ? (
          <button type="button" className="tl-link" onClick={() => onOpenTerminal(termId)} title={t("term.openInTerminal")}>
            <TerminalIcon size={11} />
            {t("term.openInTerminal")}
          </button>
        ) : undefined
      }
    />
  );
}

/** The reasoning text; follows new output until the reader scrolls up. */
function Viewport({ text, tall }: { text: string; tall: boolean }) {
  const box = useRef<HTMLDivElement>(null);
  const follow = useRef(true);
  const lastTop = useRef(0);
  useLayoutEffect(() => {
    const el = box.current;
    if (el && follow.current) el.scrollTop = el.scrollHeight;
  }, [text]);
  return (
    <div
      ref={box}
      className={`think-viewport ${tall ? "tall" : ""}`}
      onScroll={(e) => {
        const el = e.currentTarget;
        // Only a move upwards is the reader's; appended text must not stop the following.
        if (el.scrollTop < lastTop.current - 1) follow.current = false;
        else if (el.scrollHeight - el.scrollTop - el.clientHeight < 8) follow.current = true;
        lastTop.current = el.scrollTop;
      }}
    >
      {text}
    </div>
  );
}

/**
 * One reasoning block: open while it streams, folding to a one-line pill when the model moves
 * on. Clicking it while it streams pins it open.
 */
function ThinkingItem({ block, folds }: { block: ThinkingBlock; folds: Folds }) {
  const { t } = useI18n();
  const seconds = useSeconds();
  const streaming = block.status === "streaming";
  const now = useNow(streaming);
  const choice = folds.open[block.id];
  const open = choice ?? streaming;
  const pinned = choice === true;
  const label = streaming
    ? t("thread.thinkingElapsed", { sec: seconds(block.startedAt == null ? 0 : Math.max(0, now - block.startedAt)) })
    : block.durationMs != null
      ? t("thread.thoughtFor", { sec: seconds(block.durationMs) })
      : t("thread.thought");
  return (
    <div className={`think ${streaming ? "streaming" : ""} ${open ? "open" : ""}`}>
      <button
        type="button"
        className="tl-row tl-think-row"
        aria-expanded={open}
        title={streaming && !pinned ? t("thread.pinThinking") : undefined}
        onClick={() => folds.set(block.id, streaming && choice === undefined ? true : !open)}
      >
        <span className="tl-icon">{streaming ? <span className="pulse" /> : <BrainIcon size={14} />}</span>
        <span className="tl-hint">{label}</span>
        {streaming && pinned && <span className="tl-chip">{t("thread.pinned")}</span>}
        <span className="tl-end">
          <span className="tl-chev">
            <ChevronRightIcon size={14} />
          </span>
        </span>
      </button>
      <Collapse open={open}>
        <Viewport text={block.text} tall={!streaming && !pinned} />
      </Collapse>
    </div>
  );
}

/** Three or more consecutive calls of one tool, folded into one `×N` row over their own rows. */
function BatchRow({ calls, tools }: { calls: ToolCall[]; tools: ToolState }) {
  const { fmt } = useI18n();
  const [open, setOpen] = useState(false);
  const results = calls.map((c) => tools.results.get(c.id));
  const state: ToolStatus = calls.some((c) => tools.running.has(c.id))
    ? "running"
    : results.some((r) => r?.is_error)
      ? "error"
      : results.every(Boolean)
        ? "ok"
        : "pending";
  const total = calls.reduce((sum, c) => sum + (tools.times[c.id]?.ms ?? 0), 0);
  const last = calls[calls.length - 1];
  return (
    <div className={`tl ${state} ${open ? "open" : ""}`}>
      <button type="button" className="tl-row" aria-expanded={open} onClick={() => setOpen(!open)}>
        <span className="tl-icon">{toolIcon(last.name)}</span>
        <span className="tl-name">{shownCall(last).name}</span>
        <span className="tl-chip">×{calls.length}</span>
        <span className="tl-hint">{batchHint(calls, results)}</span>
        <span className="tl-end">
          <StatusDot state={state} />
          {total > 0 && <span className="tl-ms">{fmt.ms(total)}</span>}
          <span className="tl-chev">
            <ChevronRightIcon size={14} />
          </span>
        </span>
      </button>
      <Collapse open={open}>
        <div className="tl-batch">
          {calls.map((c) => (
            <ToolLine compact key={c.id} sessionId={tools.sessionId} call={c} result={tools.results.get(c.id)} running={tools.running.has(c.id)} awaitingApproval={tools.awaitingApproval?.has(c.id)} draftBytes={tools.draftBytes?.[c.id]} ms={tools.times[c.id]?.ms} liveOutput={tools.liveOutputs[c.id]} onJumpToSeq={tools.onJumpToSeq} onPrompt={tools.onPrompt} terminals={tools.terminals} onOpenTerminal={tools.onOpenTerminal} />
          ))}
        </div>
      </Collapse>
    </div>
  );
}

type Step = { block: ThinkingBlock } | { calls: ToolCall[] };

/** The timeline's rows in order; a run of calls of one tool (even across turns) folds into one. */
function steps(items: WorkBlock[]): Step[] {
  const out: Step[] = [];
  let pending: ToolCall[] = [];
  const flush = () => {
    for (const run of batchRuns(pending, 3, NEVER_BATCH)) out.push({ calls: run });
    pending = [];
  };
  for (const b of items) {
    if (b.type === "thinking") {
      flush();
      out.push({ block: b });
    } else pending.push(...b.calls);
  }
  flush();
  return out;
}

/** Tools whose calls are never folded together: each one is worth its own row. */
const NEVER_BATCH = ["run_command", "ask_user", "spawn_subagent", "spawn_acp_subagent", "write_file", "edit_file"];

/**
 * A run of reasoning and tool calls with no answer text in between, as one timeline: a header
 * line (`9 steps · 4.2 s · 1 error`) over a quiet rail of rows. It stays open while it is in
 * progress and folds to the header afterwards.
 */
export function WorkSegment({ id, items, active, tools, folds }: { id: string; items: WorkBlock[]; active: boolean; tools: ToolState; folds: Folds }) {
  const { t, fmt } = useI18n();
  const calls = items.flatMap((b) => (b.type === "tool_group" ? b.calls : []));
  const thoughts = items.filter((b): b is ThinkingBlock => b.type === "thinking");
  // A lone thought is its own summary line.
  const summarized = calls.length > 0 || items.length > 1;
  const pinnedInside = thoughts.some((b) => folds.open[b.id] === true);
  const choice = folds.open[id];
  const open = choice ?? (active || pinnedInside);
  const showBody = !summarized || open;

  const thinkMs = thoughts.reduce((sum, b) => sum + (b.durationMs ?? 0), 0);
  const toolMs = calls.reduce((sum, c) => sum + (tools.times[c.id]?.ms ?? 0), 0);
  const failed = calls.filter((c) => tools.results.get(c.id)?.is_error).length;
  const count = thoughts.length + calls.length;
  const tone = active ? "running" : "ok";

  return (
    <section className="work tl-group">
      {summarized && (
        <button type="button" className={`tl-group-head ${open ? "open" : ""}`} aria-expanded={open} onClick={() => folds.set(id, !open)}>
          <span className={`tl-group-dot ${tone}`} />
          <span className="tl-group-label">{t("tl.steps", { count })}</span>
          <span className="tl-group-meta">
            {thinkMs + toolMs > 0 && ` · ${fmt.ms(thinkMs + toolMs)}`}
            {failed > 0 && ` · ${t("thread.errors", { count: failed })}`}
          </span>
          <span className="tl-chev">
            <ChevronRightIcon size={14} />
          </span>
        </button>
      )}
      <Collapse open={showBody}>
        <div className={summarized ? "tl-rail" : undefined}>
          {steps(items).map((e) =>
            "block" in e ? (
              <ThinkingItem key={e.block.id} block={e.block} folds={folds} />
            ) : e.calls.length > 1 ? (
              <BatchRow key={e.calls[0].id} calls={e.calls} tools={tools} />
            ) : (
              <ToolLine key={e.calls[0].id} sessionId={tools.sessionId} call={e.calls[0]} result={tools.results.get(e.calls[0].id)} running={tools.running.has(e.calls[0].id)} awaitingApproval={tools.awaitingApproval?.has(e.calls[0].id)} draftBytes={tools.draftBytes?.[e.calls[0].id]} ms={tools.times[e.calls[0].id]?.ms} liveOutput={tools.liveOutputs[e.calls[0].id]} onJumpToSeq={tools.onJumpToSeq} onPrompt={tools.onPrompt} terminals={tools.terminals} onOpenTerminal={tools.onOpenTerminal} />
            ),
          )}
        </div>
      </Collapse>
    </section>
  );
}
