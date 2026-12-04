import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { errorText, sessions } from "../../api";
import type { TerminalInfo, ToolCall, ToolResult } from "../../api/types";
import { ChevronRightIcon, TerminalIcon, ToolIcon } from "../../brand/Icons";
import type { ToolTimes } from "../../hooks/useSessionStream";
import { useI18n } from "../../i18n";
import { shownCall } from "../../lib/toolCall";
import { JsonView } from "../common";
import { ToolLocations } from "./AcpPhase3Chat";
import { Collapse } from "../ui";
import type { ThinkingBlock, WorkBlock } from "./blocks";
import { HistoryToolCard, isHistoryTool } from "./HistoryToolCard";
import { ToolCard } from "./ToolCard";
import { parseSandboxRun } from "../../api/sandbox";
import { SandboxBadge, SandboxBlockedCard } from "./SandboxBadge";

/** The user's explicit open / closed choices, by block id. Absent means "follow the default". */
export interface Folds {
  open: Record<string, boolean>;
  set: (id: string, open: boolean) => void;
}

export interface ToolState {
  sessionId: string;
  results: Map<string, ToolResult>;
  running: Set<string>;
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

const hasInput = (args: unknown) => !(args == null || (typeof args === "object" && Object.keys(args).length === 0));

/** The cache id named in a truncated result's notice (see `oort_agent::output`). */
const cachedId = (content: string) => /(?:Output truncated|JSON output truncated)[^\]]*?id="(out_[0-9a-f]+)"/.exec(content)?.[1];

/** More text than this makes the page sluggish. */
const FULL_OUTPUT_SHOWN = 200_000;

/** The result as the model saw it, with the cached full output one click away. */
function ResultText({ sessionId, result }: { sessionId: string; result: ToolResult }) {
  const { t, fmt } = useI18n();
  const [full, setFull] = useState<string | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const id = cachedId(result.content);
  const load = async (outputId: string) => {
    setLoading(true);
    setFailure(null);
    try {
      setFull((await sessions.toolOutput(sessionId, outputId)).content);
    } catch (e) {
      setFailure(errorText(e));
    } finally {
      setLoading(false);
    }
  };
  return (
    <>
      <pre className={result.is_error ? "error-text" : ""}>{full?.slice(0, FULL_OUTPUT_SHOWN) ?? result.content}</pre>
      {full != null && full.length > FULL_OUTPUT_SHOWN && <div className="label">{t("thread.fullOutputClipped", { shown: fmt.number(FULL_OUTPUT_SHOWN) })}</div>}
      {failure && <div className="error-text">{failure}</div>}
      {id && full == null && (
        <button type="button" className="btn ghost small" disabled={loading} onClick={() => load(id)}>
          {t("thread.showFullOutput")}
        </button>
      )}
    </>
  );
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

function ToolLine({ sessionId, call, result, running, ms, liveOutput, onJumpToSeq, onPrompt, terminals, onOpenTerminal }: { sessionId: string; call: ToolCall; result?: ToolResult; running: boolean; ms?: number; liveOutput?: string; onJumpToSeq?: (seq: number) => void; onPrompt?: (text: string) => Promise<void>; terminals?: TerminalInfo[]; onOpenTerminal?: (termId: string) => void }) {
  const { t, fmt } = useI18n();
  if (isHistoryTool(call.name)) {
    return (
      <HistoryToolCard
        sessionId={sessionId}
        call={call}
        result={result}
        running={running}
        ms={ms}
        onJumpToSeq={onJumpToSeq}
      />
    );
  }
  const state = result ? (result.is_error ? "error" : "ok") : running ? "running" : "pending";
  const shown = shownCall(call);
  const sbx = call.name === "run_command" ? parseSandboxRun(result?.content) : null;
  const termId = terminalIdForCall(call, result, terminals);
  const args = (call.arguments ?? {}) as { command?: string; cwd?: string };
  return (
    <ToolCard
      state={state}
      icon={<ToolIcon size={13} />}
      name={shown.name}
      meta={ms != null ? fmt.ms(ms) : undefined}
      liveOutput={liveOutput}
      badge={sbx ? <SandboxBadge network={sbx.network} driver={sbx.driver} /> : undefined}
      action={
        termId && onOpenTerminal ? (
          <button
            type="button"
            className="tool-open-term-btn"
            onClick={() => onOpenTerminal(termId)}
            title={t("term.openInTerminal")}
          >
            <TerminalIcon size={11} />
            <span>{t("term.openInTerminal")}</span>
          </button>
        ) : undefined
      }
      footer={sbx?.blocked && result?.is_error && typeof args.command === "string" ? <SandboxBlockedCard run={sbx} command={args.command} cwd={args.cwd} onPrompt={onPrompt} /> : undefined}
    >
      <ToolLocations args={call.arguments} />
      {hasInput(shown.arguments) && (
        <>
          <div className="label">{t("thread.input")}</div>
          <JsonView value={shown.arguments} />
        </>
      )}
      {!hasInput(shown.arguments) && !result && <div className="label">{t("thread.noInput")}</div>}
      {result && (
        <>
          <div className="label">{result.is_error ? t("common.error") : t("thread.result")}</div>
          <ResultText sessionId={sessionId} result={result} />
        </>
      )}
    </ToolCard>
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
        className="activity-row"
        aria-expanded={open}
        title={streaming && !pinned ? t("thread.pinThinking") : undefined}
        onClick={() => folds.set(block.id, streaming && choice === undefined ? true : !open)}
      >
        {streaming && <span className="pulse" />}
        <span>{label}</span>
        {streaming && pinned && <span className="pill">{t("thread.pinned")}</span>}
        <span className="chev">
          <ChevronRightIcon size={13} />
        </span>
      </button>
      <Collapse open={open}>
        <Viewport text={block.text} tall={!streaming && !pinned} />
      </Collapse>
    </div>
  );
}

/**
 * A run of reasoning and tool calls with no answer text in between. While it is in progress its
 * steps are listed in place; afterwards it folds to one summary line. Expanding it shows the
 * same steps in the same order.
 */
export function WorkSegment({ id, items, active, tools, folds }: { id: string; items: WorkBlock[]; active: boolean; tools: ToolState; folds: Folds }) {
  const { t } = useI18n();
  const seconds = useSeconds();
  const calls = items.flatMap((b) => (b.type === "tool_group" ? b.calls : []));
  const thoughts = items.filter((b): b is ThinkingBlock => b.type === "thinking");
  // A lone thought is its own summary line.
  const summarized = calls.length > 0 || items.length > 1;
  const pinnedInside = thoughts.some((b) => folds.open[b.id] === true);
  const open = folds.open[id] ?? pinnedInside;
  const showBody = !summarized || active || open;

  const timed = thoughts.filter((b) => b.durationMs != null);
  const parts = [
    thoughts.length === 0
      ? null
      : timed.length > 0
        ? t("thread.thoughtFor", { sec: seconds(timed.reduce((sum, b) => sum + (b.durationMs ?? 0), 0)) })
        : t("thread.thought"),
    calls.length > 0 ? t("thread.tools", { count: calls.length }) : null,
  ].filter(Boolean);
  const failed = calls.filter((c) => tools.results.get(c.id)?.is_error).length;

  return (
    <div className="work">
      {/* Folds as the body unfolds (and back), so the swap does not jump. */}
      <Collapse open={summarized && !active} className="work-summary">
        <div className={`activity ${open ? "open" : ""}`}>
          <button className="activity-row" aria-expanded={open} onClick={() => folds.set(id, !open)}>
            <span>{parts.join(" · ")}</span>
            {failed > 0 && <span className="pill danger">{t("thread.errors", { count: failed })}</span>}
            <span className="chev">
              <ChevronRightIcon size={13} />
            </span>
          </button>
        </div>
      </Collapse>
      <Collapse open={showBody}>
        <div className={summarized ? "work-body" : undefined}>
          {items.map((b) =>
            b.type === "thinking" ? (
              <ThinkingItem key={b.id} block={b} folds={folds} />
            ) : (
              <div key={b.id} className="tool-group">
                {b.calls.map((c) => (
                  <ToolLine key={c.id} sessionId={tools.sessionId} call={c} result={tools.results.get(c.id)} running={tools.running.has(c.id)} ms={tools.times[c.id]?.ms} liveOutput={tools.liveOutputs[c.id]} onJumpToSeq={tools.onJumpToSeq} onPrompt={tools.onPrompt} terminals={tools.terminals} onOpenTerminal={tools.onOpenTerminal} />
                ))}
              </div>
            ),
          )}
        </div>
      </Collapse>
    </div>
  );
}
