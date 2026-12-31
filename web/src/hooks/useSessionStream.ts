import { NO_RUN, trackRun, type Run } from "../lib/botStage";
import { useCallback, useEffect, useRef, useState } from "react";
import { errorText, sessions, terminals } from "../api";
import { adoptCompaction, endCompaction, pushCompactionDelta, startCompaction, type CompactionOutcome, type LiveCompaction } from "../lib/compaction";
import { mergeNotices, mergeSnapshot, PAGE_SIZE, prependPage, pruneFinishedTools } from "../lib/history";
import type { AcpSessionView } from "../api/acp";
import type { AgentEvent, Citation, ContentPart, Envelope, LiveElicitation, LiveTurnWire, PlanStep, SessionDetail, TerminalInfo, ToolCall, ToolResult, WaitingInfo } from "../api/types";
import { ApiError } from "../api/client";
import { isPrivateSession } from "../lib/privateChat";
import { computePlanDeltaIds } from "../lib/sessionGoal";
import { forgetModelInfo } from "./useModelInfo";

/** Live progress of one subagent (keyed by the parent's tool call id). */
export interface SubagentLive {
  subSessionId: string;
  profile: string;
  turns: number;
  /** Tool the child is running right now. */
  currentTool: string | null;
  toolsRun: number;
  startedAt: number;
  lastAt: number;
  done: boolean;
}

/** One LLM call of the turn in progress, until the snapshot contains its message. */
export interface LiveStep {
  /** The message's seq in the history. */
  seq: number;
  thinking: string;
  thinkingStartedAt: number | null;
  /** Set once reasoning has ended. */
  thinkingMs: number | null;
  text: string;
  /** Wall-clock timestamps of the first and most recent streamed delta (for live tok/s). */
  firstDeltaAt: number | null;
  lastDeltaAt: number | null;
  /** Provider-hosted server tool events observed during streaming. */
  serverTools: ContentPart[];
  /** Citations observed during streaming. */
  citations: Citation[];
  /**
   * Calls whose arguments are still arriving: raw JSON text for UI tools, only the target and
   * size so far (`light`) for every other tool.
   */
  drafts: LiveDraft[];
  /** The committed message; `null` while streaming. */
  parts: ContentPart[] | null;
}

export interface LiveDraft {
  id: string;
  name: string;
  args: string;
  light?: { target?: [string, string]; bytes: number };
}

/** What the snapshot does not have yet (deltas are never part of it). */
export interface Live {
  turn: number | null;
  steps: LiveStep[];
  runningTools: ToolCall[];
  /** Results received via `tool_finished` before their batch commits to the snapshot. */
  finishedTools: Record<string, ToolResult>;
  toolOutputs: Record<string, string>;
  /** A compaction summary is being written. */
  compacting: boolean;
  /** Its live output; kept once it is over, for a dialog that is still open. */
  compaction: LiveCompaction | null;
  /** `up_to_index` boundaries of compactions observed on this stream, anchored in place in the thread. */
  compactions: number[];
  /** Transient startup, connection, or review activity shown in the thread. */
  waiting: WaitingInfo | null;
  /** Open questions of running tools (MCP elicitation). */
  elicitations: LiveElicitation[];
  /** How the run in progress is going, for the figure of a bot (#328). */
  run: Run;
}

export const EMPTY_LIVE: Live = { turn: null, steps: [], runningTools: [], finishedTools: {}, toolOutputs: {}, compacting: false, compaction: null, compactions: [], waiting: null, elicitations: [], run: NO_RUN };

const seqOf = (blockId: string) => Number(blockId.split(":")[0]);
const emptyStep = (seq: number): LiveStep => ({
  seq,
  thinking: "",
  thinkingStartedAt: null,
  thinkingMs: null,
  text: "",
  firstDeltaAt: null,
  lastDeltaAt: null,
  serverTools: [],
  citations: [],
  drafts: [],
  parts: null,
});

function updateStep(live: Live, blockId: string, update: (s: LiveStep) => LiveStep): Live {
  const seq = seqOf(blockId);
  const old = live.steps.find((s) => s.seq === seq);
  const next = update(old ?? emptyStep(seq));
  return { ...live, waiting: null, steps: old ? live.steps.map((s) => (s === old ? next : s)) : [...live.steps, next] };
}

/** Drops output that will never be committed; committed steps stay until the snapshot has them. */
const committedOnly = (live: Live): Live => ({ ...live, steps: live.steps.filter((s) => s.parts) });

/** Marks a running compaction as over; one that already ended keeps its outcome. */
const compactionOver = (live: Live, outcome: CompactionOutcome) => ({ compacting: false, compaction: endCompaction(live.compaction, outcome, Date.now()) });

export type ConnState = "connecting" | "open" | "reconnecting" | "closed";

export interface LogEntry {
  /** Stable across new entries (the server's `seq` can be missing). */
  id: number;
  seq: number | null;
  /** Event name, e.g. `connected` or `tool_finished`. */
  type: string;
  /** Short supplement shown on the same line. */
  text: string;
  error: boolean;
  /** The payload, shown when the line is expanded. */
  data?: unknown;
  at: number;
}

let logId = 0;

/** Client-measured tool durations (`tool_started` → `tool_finished`), kept per browser tab. */
export type ToolTimes = Record<string, { startedAt: number; ms?: number }>;

function fromWire(l: LiveTurnWire, held: Live): Live {
  const block = l.thinking_block ?? l.text_block ?? l.draft_block;
  const step: LiveStep | null = block
    ? {
        ...emptyStep(seqOf(block)),
        thinking: l.thinking,
        thinkingStartedAt: l.thinking_elapsed_ms == null ? null : Date.now() - l.thinking_elapsed_ms,
        thinkingMs: l.thinking_ms,
        text: l.text,
        drafts: [
          ...(l.tool_drafts ?? []).map((d) => ({ id: d.call_id, name: d.name, args: d.arguments })),
          ...(l.drafting ?? []).map((d) => ({ id: d.call_id, name: d.name, args: "", light: { target: d.target, bytes: d.args_bytes } })),
        ],
      }
    : null;
  return {
    turn: l.turn,
    steps: step ? [step] : [],
    runningTools: l.running_tools,
    finishedTools: {},
    toolOutputs: l.tool_outputs ?? {},
    compacting: !!l.compacting,
    compaction: adoptCompaction(held.compaction, l.compaction, Date.now()),
    compactions: [],
    waiting: l.waiting ?? null,
    elicitations: l.elicitations ?? [],
    run: { ...held.run, open: l.turn != null },
  };
}

/** Supplement for a log line; the event name is shown separately. */
function describe(ev: AgentEvent): string {
  switch (ev.event) {
    case "turn_started":
      return `turn ${ev.turn}`;
    case "subagent":
      return `${ev.profile}: ${ev.inner.event} ${describe(ev.inner)}`;
    case "plan_updated":
      return `${ev.steps.filter((s) => s.status === "done").length}/${ev.steps.length} done`;
    case "tool_started":
      return ev.call.name;
    case "tool_finished":
      return `${ev.result.name ?? ev.result.tool_call_id} ${ev.result.is_error ? "failed" : "ok"}`;
    case "tool_output_truncated":
      return `${ev.name} ${ev.original_bytes} → ${ev.sent_bytes} bytes${ev.output_id ? ` (${ev.output_id})` : ""}`;
    case "approval_required":
      return `${ev.calls.map((c) => c.name).join(", ")}`;
    case "approval_evaluated":
      return `${ev.tool_name} → ${ev.decision} (${ev.source}, ${ev.latency_ms}ms)${ev.reason ? `: ${ev.reason}` : ""}`;
    case "interrupted":
      return `during ${ev.during}`;
    case "compacted":
      return `epoch ${ev.epoch} (up to #${ev.up_to_index})`;
    case "usage":
      return `in=${ev.usage.input_tokens} cached=${ev.usage.cache_read_tokens ?? 0} out=${ev.usage.output_tokens}`;
    case "llm_call":
      return `ttft=${ev.stats.ttft_ms ?? "—"}ms total=${ev.stats.latency_ms}ms`;
    case "waiting":
      return ev.info ? `${ev.info.kind}${ev.info.target ? ` (${ev.info.target})` : ""}` : "cleared";
    case "phase_changed":
      return `→ ${ev.phase}`;
    case "notice":
      return `${ev.level}: ${ev.message}`;
    case "steer_applied":
      return `${ev.count}`;
    case "steer_queued":
    case "steer_injected":
      return ev.text.length > 60 ? `${ev.text.slice(0, 59)}…` : ev.text;
    case "halted":
      return `${ev.reason}`;
    default:
      return "";
  }
}

function isError(ev: AgentEvent): boolean {
  if (ev.event === "subagent") return isError(ev.inner);
  return ev.event === "halted" || (ev.event === "tool_finished" && ev.result.is_error) || /error|failed/.test(ev.event);
}

const timesKey = (id: string) => `oort.toolTimes.${id}`;

/**
 * Snapshot + SSE for one session.
 *
 * The browser's `EventSource` reconnects by itself after a dropped connection and sends
 * `Last-Event-ID`, so the server can replay what was missed (`hello.resumed`). When it cannot
 * (server restart, replay buffer exceeded, page reload) the hello carries the in-progress turn
 * and we refetch the snapshot. If the connection is closed for good (e.g. HTTP error), we
 * reconnect with backoff.
 */
export function useSessionStream(
  id: string | null,
  onDeleted?: () => void,
  onCompaction?: (outcome: "done" | "skipped") => void,
) {
  const [detail, setDetail] = useState<SessionDetail | null>(null);
  const [live, setLive] = useState<Live>(EMPTY_LIVE);
  const [log, setLog] = useState<LogEntry[]>([]);
  const [conn, setConn] = useState<ConnState>("connecting");
  const [error, setError] = useState<string | null>(null);
  const [toolTimes, setToolTimes] = useState<ToolTimes>({});
  const [subagents, setSubagents] = useState<Record<string, SubagentLive>>({});
  const [plan, setPlan] = useState<PlanStep[] | null>(null);
  const [planDeltaIds, setPlanDeltaIds] = useState<Set<string>>(() => new Set());
  const [planStreaming, setPlanStreaming] = useState(false);
  const [sessionTerminals, setSessionTerminals] = useState<TerminalInfo[]>([]);
  // Messages announced as queued (`steer_queued`) and not yet applied. A native loop holds them
  // in memory until its next step, so the snapshot does not list them; an ACP session's do.
  const [announced, setAnnounced] = useState<string[]>([]);
  const seedQueued = useRef(true);
  const timer = useRef<number | undefined>(undefined);
  const onDeletedRef = useRef(onDeleted);
  onDeletedRef.current = onDeleted;
  const onCompactionRef = useRef(onCompaction);
  onCompactionRef.current = onCompaction;

  const detailRef = useRef(detail);
  detailRef.current = detail;
  const refreshSeq = useRef(0);

  const refresh = useCallback(async () => {
    if (!id) return;
    const seq = ++refreshSeq.current;
    try {
      // `since`: everything that arrived after what is held, so there is never a gap.
      const held = detailRef.current?.id === id ? detailRef.current.history.total_count : undefined;
      const next = await sessions.getTail(id, PAGE_SIZE, held);
      if (seq !== refreshSeq.current) return;
      setDetail((prev) => mergeSnapshot(prev, next));
      setLive((l) => {
        const finishedTools = pruneFinishedTools(l.finishedTools, next.raw);
        return finishedTools === l.finishedTools ? l : { ...l, finishedTools };
      });
      if (seedQueued.current) {
        seedQueued.current = false;
        setAnnounced(next.queued ?? []);
      }
      setError(null);
    } catch (e) {
      if (seq !== refreshSeq.current) return;
      // A private chat (#278) that expired, or a restarted server: start afresh.
      if (isPrivateSession(id) && e instanceof ApiError && e.status === 404) return onDeletedRef.current?.();
      setError(errorText(e));
    }
  }, [id]);

  const loadingOlder = useRef(false);
  /** Loads the page before what is held. `beforeApply` runs just before it is shown. */
  const loadOlder = useCallback(
    async (beforeApply?: () => void) => {
      const held = detailRef.current;
      if (!id || held?.id !== id || !held.history.has_more || loadingOlder.current) return;
      loadingOlder.current = true;
      try {
        const page = await sessions.messages(id, held.history.oldest_seq, PAGE_SIZE);
        beforeApply?.();
        setDetail((d) => d && prependPage(d, page));
      } finally {
        loadingOlder.current = false;
      }
    },
    [id],
  );

  // Coalesce bursts of events into one snapshot fetch, and invalidate any older in-flight fetch.
  const scheduleRefresh = useCallback(() => {
    refreshSeq.current += 1;
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(refresh, 80);
  }, [refresh]);

  useEffect(() => {
    setDetail(null);
    setLive(EMPTY_LIVE);
    setSubagents({});
    setPlan(null);
    setPlanDeltaIds(new Set());
    setPlanStreaming(false);
    setAnnounced([]);
    seedQueued.current = true;
    setLog([]);
    setError(null);
    if (!id) return;
    try {
      setToolTimes(JSON.parse(sessionStorage.getItem(timesKey(id)) ?? "{}"));
    } catch {
      setToolTimes({});
    }

    setSessionTerminals([]);
    terminals
      .list(id)
      .then((list) => {
        if (!stopped) setSessionTerminals(list);
      })
      .catch(() => {});

    let es: EventSource | null = null;
    let retry: number | undefined;
    let backoff = 1000;
    let stopped = false;
    const push = (seq: number | null, type: string, text = "", data?: unknown, error = false) => {
      const entry: LogEntry = { id: ++logId, seq, type, text, error, data, at: Date.now() };
      setLog((l) => [...l.slice(-299), entry]);
    };
    const recordTime = (callId: string, update: (t: ToolTimes[string] | undefined) => ToolTimes[string]) =>
      setToolTimes((all) => {
        const next = { ...all, [callId]: update(all[callId]) };
        if (!isPrivateSession(id)) sessionStorage.setItem(timesKey(id), JSON.stringify(next));
        return next;
      });

    const follow = (ev: Parameters<typeof trackRun>[1]) =>
      setLive((l) => {
        const run = trackRun(l.run, ev);
        return run === l.run ? l : { ...l, run };
      });

    const apply = (ev: AgentEvent) => {
      switch (ev.event) {
        case "text_delta":
          setLive((l) => {
            const now = Date.now();
            return updateStep(l, ev.block_id, (s) => ({
              ...s,
              text: s.text + ev.delta,
              firstDeltaAt: s.firstDeltaAt ?? now,
              lastDeltaAt: now,
            }));
          });
          return;
        case "thinking_delta":
          setLive((l) => {
            const now = Date.now();
            return updateStep(l, ev.block_id, (s) => ({
              ...s,
              thinking: s.thinking + ev.delta,
              thinkingStartedAt: s.thinkingStartedAt ?? now,
              thinkingMs: null,
              firstDeltaAt: s.firstDeltaAt ?? now,
              lastDeltaAt: now,
            }));
          });
          return;
        case "thinking_end":
          setLive((l) => updateStep(l, ev.block_id, (s) => ({ ...s, thinkingMs: ev.duration_ms })));
          return;
        case "server_tool_use":
          setLive((l) =>
            updateStep(l, ev.block_id, (s) => ({
              ...s,
              serverTools: [
                ...s.serverTools,
                { kind: "server_tool_use", id: ev.id, name: ev.name, action: ev.action, input: ev.input },
              ],
            })),
          );
          return;
        case "server_tool_result":
          setLive((l) =>
            updateStep(l, ev.block_id, (s) => ({
              ...s,
              serverTools: [
                ...s.serverTools,
                { kind: "server_tool_result", tool_use_id: ev.tool_use_id, name: ev.name, summary: ev.summary, is_error: ev.is_error },
              ],
            })),
          );
          return;
        case "citation":
          setLive((l) =>
            updateStep(l, ev.block_id, (s) => ({
              ...s,
              citations: s.citations.some((c) => c.url === ev.citation.url) ? s.citations : [...s.citations, ev.citation],
            })),
          );
          return;
        case "tool_args_delta":
          setLive((l) => {
            const now = Date.now();
            return updateStep(l, ev.block_id, (s) => ({
              ...s,
              firstDeltaAt: s.firstDeltaAt ?? now,
              lastDeltaAt: now,
              drafts: s.drafts.some((d) => d.id === ev.call_id)
                ? s.drafts.map((d) => (d.id === ev.call_id ? { ...d, args: d.args + ev.delta } : d))
                : [...s.drafts, { id: ev.call_id, name: ev.name, args: ev.delta }],
            }));
          });
          return;
        case "tool_call_draft":
          setLive((l) =>
            updateStep(l, ev.block_id, (s) => {
              const light = { target: ev.target, bytes: ev.args_bytes };
              return {
                ...s,
                drafts: s.drafts.some((d) => d.id === ev.call_id)
                  ? s.drafts.map((d) => (d.id === ev.call_id ? { ...d, light } : d))
                  : [...s.drafts, { id: ev.call_id, name: ev.name, args: "", light }],
              };
            }),
          );
          return;
        case "waiting":
          setLive((l) => ({ ...l, waiting: ev.info ?? null }));
          return;
        case "elicitation_requested":
          setLive((l) => ({
            ...l,
            waiting: null,
            elicitations: [...l.elicitations.filter((e) => e.request_id !== ev.request_id), { call_id: ev.call_id, request_id: ev.request_id, request: ev.request }],
          }));
          return;
        case "elicitation_resolved":
          setLive((l) => ({ ...l, elicitations: l.elicitations.filter((e) => e.request_id !== ev.request_id) }));
          return;
        case "approval_required":
          setLive((l) => (l.waiting ? { ...l, waiting: null } : l));
          scheduleRefresh();
          return;
        case "turn_started":
          setLive((l) => ({ ...committedOnly(l), turn: ev.turn, runningTools: [], toolOutputs: {}, waiting: null, elicitations: [] }));
          setDetail((d) => (d && d.status === "idle" ? { ...d, status: "running" } : d));
          scheduleRefresh();
          return;
        case "tool_started":
          recordTime(ev.call.id, () => ({ startedAt: Date.now() }));
          setLive((l) => ({ ...l, waiting: null, runningTools: [...l.runningTools, ev.call] }));
          return;
        case "tool_output_delta":
          setLive((l) => {
            const prev = l.toolOutputs[ev.call_id] ?? "";
            const next = prev.length >= 65536 ? prev : (prev + ev.delta).slice(0, 65536);
            return { ...l, toolOutputs: { ...l.toolOutputs, [ev.call_id]: next } };
          });
          return;
        case "tool_finished":
          recordTime(ev.result.tool_call_id, (t) => ({
            startedAt: t?.startedAt ?? Date.now(),
            ms: t ? Date.now() - t.startedAt : undefined,
          }));
          setLive((l) => {
            const { [ev.result.tool_call_id]: _drop, ...rest } = l.toolOutputs;
            return {
              ...l,
              runningTools: l.runningTools.filter((c) => c.id !== ev.result.tool_call_id),
              finishedTools: { ...l.finishedTools, [ev.result.tool_call_id]: ev.result },
              toolOutputs: rest,
              elicitations: l.elicitations.filter((e) => e.call_id !== ev.result.tool_call_id),
            };
          });
          scheduleRefresh();
          return;
        case "assistant_message":
          // Keep showing the step (now with its tool calls) until the snapshot catches up.
          setLive((l) => ({ ...l, waiting: null, steps: l.steps.map((s) => (s.parts ? s : { ...s, parts: ev.message.content })) }));
          scheduleRefresh();
          return;
        case "steer_queued":
          setAnnounced((q) => [...q, ev.text]);
          scheduleRefresh();
          return;
        case "steer_applied":
          setAnnounced((q) => q.slice(ev.count));
          scheduleRefresh();
          return;
        case "steer_injected":
          scheduleRefresh();
          return;
        case "compaction_started":
          setLive((l) => ({ ...l, compacting: true, compaction: startCompaction(Date.now()) }));
          return;
        case "compaction_delta":
          setLive((l) => ({ ...l, compaction: pushCompactionDelta(l.compaction, ev.kind, ev.delta, Date.now()) }));
          return;
        case "compaction_skipped":
          onCompactionRef.current?.("skipped");
          return;
        case "notice": {
          const { event: _, ...notice } = ev;
          setDetail((d) => d && { ...d, notices: mergeNotices(d.notices, [notice]) });
          // Without a snapshot yet, the one on its way may be too old to have it.
          scheduleRefresh();
          return;
        }
        case "compacted":
          setLive((l) => ({
            ...l,
            ...compactionOver(l, "done"),
            compactions: l.compactions.includes(ev.up_to_index)
              ? l.compactions
              : [...l.compactions, ev.up_to_index].sort((a, b) => a - b),
          }));
          onCompactionRef.current?.("done");
          scheduleRefresh();
          return;
        case "interrupted":
          setPlanStreaming(false);
          setLive((l) => ({ ...committedOnly(l), ...compactionOver(l, "stopped"), waiting: null }));
          scheduleRefresh();
          return;
        case "completed":
          setPlanStreaming(false);
          setLive((l) => ({ ...committedOnly(l), ...compactionOver(l, "stopped"), runningTools: [], toolOutputs: {}, waiting: null, elicitations: [] }));
          setDetail((d) => (d && d.status === "running" ? { ...d, status: "idle" } : d));
          scheduleRefresh();
          return;
        case "halted":
          setPlanStreaming(false);
          setLive((l) => ({ ...committedOnly(l), ...compactionOver(l, "stopped"), runningTools: [], toolOutputs: {}, waiting: null, elicitations: [] }));
          setDetail((d) => (d && d.status !== "halted" ? { ...d, status: "halted" } : d));
          scheduleRefresh();
          return;
        case "usage":
          return;
        case "plan_updated":
          setPlan((prev) => {
            setPlanDeltaIds(computePlanDeltaIds(prev, ev.steps));
            return ev.steps;
          });
          setPlanStreaming(true);
          return;
        case "acp_state_updated":
          if (ev.state && typeof ev.state === "object") {
            // A running agent sends only what changes; the rest stays until the refetch.
            setDetail((d) => (d ? { ...d, acp: { ...d.acp, ...ev.state } as AcpSessionView } : d));
          }
          scheduleRefresh();
          return;
        case "title_updated":
          // Shown at once; the refetch also covers a snapshot request already in flight.
          setDetail((d) => d && { ...d, title: ev.title });
          scheduleRefresh();
          return;
        case "subagent": {
          const inner = ev.inner;
          setSubagents((all) => {
            const now = Date.now();
            const cur: SubagentLive = all[ev.tool_call_id] ?? {
              subSessionId: ev.sub_session_id,
              profile: ev.profile,
              turns: 0,
              currentTool: null,
              toolsRun: 0,
              startedAt: now,
              lastAt: now,
              done: false,
            };
            const next = { ...cur, lastAt: now };
            // An external agent's subagent may be given more work after it finished (#181).
            if (inner.event === "turn_started") {
              next.turns = inner.turn;
              next.done = false;
            }
            if (inner.event === "tool_started") next.currentTool = inner.call.name;
            if (inner.event === "tool_finished") {
              next.currentTool = null;
              next.toolsRun += 1;
            }
            if (inner.event === "completed" || inner.event === "halted") next.done = true;
            return { ...all, [ev.tool_call_id]: next };
          });
          return;
        }
        default:
          scheduleRefresh();
      }
    };

    const connect = () => {
      if (stopped) return;
      setConn((c) => (c === "open" ? "reconnecting" : c));
      es = new EventSource(sessions.eventsUrl(id));
      es.onerror = () => {
        if (stopped || !es) return;
        if (es.readyState === EventSource.CLOSED) {
          // The browser gave up (HTTP error): retry ourselves, slowly.
          setConn("reconnecting");
          es.close();
          if (isPrivateSession(id)) void refresh();
          retry = window.setTimeout(connect, backoff);
          backoff = Math.min(backoff * 2, 15000);
        } else {
          setConn("reconnecting"); // the browser retries with Last-Event-ID
        }
      };
      es.onmessage = (msg) => {
        const env: Envelope = JSON.parse(msg.data);
        switch (env.kind) {
          case "hello":
            backoff = 1000;
            setConn("open");
            push(env.seq, env.resumed ? "reconnected" : "connected", env.resumed ? "missed events replayed" : "");
            if (!env.resumed) {
              setLive((l) => fromWire(env.live, l));
              seedQueued.current = true;
              refresh();
            } else {
              setDetail((d) => (d && d.status !== env.status ? { ...d, status: env.status } : d));
            }
            return;
          case "agent":
            follow(env.event);
            apply(env.event);
            const inner = env.event.event === "subagent" ? env.event.inner : env.event;
            if (inner.event !== "text_delta" && inner.event !== "thinking_delta" && inner.event !== "tool_output_delta" && inner.event !== "tool_args_delta" && inner.event !== "tool_call_draft" && inner.event !== "compaction_delta") {
              push(env.seq, env.event.event, describe(env.event), env.event, isError(env.event));
            }
            return;
          case "loop_exited":
            follow({ event: "loop_exited" });
            push(env.seq, "loop_exited", env.error ?? "", env, !!env.error);
            setLive((l) => ({ ...committedOnly(l), ...compactionOver(l, "stopped"), runningTools: [], toolOutputs: {}, waiting: null, elicitations: [] }));
            if (!env.error) {
              setDetail((d) => (d && d.status === "running" ? { ...d, status: "idle" } : d));
            }
            scheduleRefresh();
            return;
          case "terminal_updated":
            setSessionTerminals((cur) => {
              if (env.removed) return cur.filter((t) => t.term_id !== env.terminal.term_id);
              const idx = cur.findIndex((t) => t.term_id === env.terminal.term_id);
              if (idx >= 0) {
                const next = cur.slice();
                next[idx] = env.terminal;
                return next;
              }
              return [...cur, env.terminal];
            });
            return;
          case "session_mode_changed":
            push(env.seq, "session_mode_changed", env.mode, env);
            setDetail((d) => d && { ...d, session_mode: env.mode });
            return;
          case "session_updated":
            push(env.seq, "session_updated", env.approval_policy, env);
            scheduleRefresh();
            return;
          case "deleted":
            push(env.seq, "deleted");
            stopped = true;
            es?.close();
            setConn("closed");
            onDeletedRef.current?.();
            return;
          case "lagged":
            push(null, "lagged", `${env.skipped} events skipped, resynced`, env);
            scheduleRefresh();
            return;
        }
      };
    };
    setConn("connecting");
    connect();

    return () => {
      stopped = true;
      refreshSeq.current += 1;
      es?.close();
      window.clearTimeout(retry);
      window.clearTimeout(timer.current);
    };
  }, [id, refresh, scheduleRefresh]);

  // The picker shows what is sent from now on. From the snapshot too: the first request of a new
  // chat is often answered before its page is connected.
  const adjusted = detail?.notices.filter((n) => n.kind === "thinking_adjusted").at(-1)?.id;
  useEffect(() => {
    if (adjusted) forgetModelInfo();
  }, [adjusted]);

  // An ACP session's queue is stored as it changes; a native one's is known from its events.
  const queued = detail?.acp ? (detail.queued ?? []) : announced;
  return { detail, live, log, conn, error, refresh, loadOlder, toolTimes, subagents, plan, planDeltaIds, planStreaming, queued, sessionTerminals };
}
