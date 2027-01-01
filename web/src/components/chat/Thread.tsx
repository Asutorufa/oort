import { Fragment, memo, useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type Ref } from "react";
import { attachmentUrl } from "../../api";
import { quietStickers } from "../stickers/Sticker";
import type { BranchPoint, Checkpoint, Provider, SessionBot, SessionDetail, SessionNotice, SessionSummary, TerminalInfo, ToolResult, TurnUsage, WaitingInfo } from "../../api/types";
import type { MarkState } from "../../brand/OortMark";
import type { Live, SubagentLive, ToolTimes } from "../../hooks/useSessionStream";
import { asWidget, responsesById, supersededWidgetCallIds, type WidgetActions } from "../../widgets/protocol";
import { WidgetShareContext } from "../../widgets/WidgetShare";
import { agentName, SubagentTimeline } from "./SubagentTimeline";
import { LoopErrorCard } from "./LoopErrorCard";
import { imagesOf } from "./MessageImages";
import { motion } from "motion/react";
import { enter } from "../../lib/motion";
import { moodOf, type Mood } from "../../lib/botStage";
import { useBotMood } from "../../hooks/useBotMood";
import { McpQuestions } from "./McpQuestions";
import { acpPreviewOf } from "./AcpApprovalCard";
import { useT } from "../../i18n";
import { liveStepTokensPerSec } from "../../lib/tokensPerSec";
import { CompressIcon } from "../../brand/Icons";
import { imageKey, imageName, markdownImages } from "../../lib/markdownImages";
import { effectiveUiCall } from "../../lib/toolCall";
import { parseDelivered, referencesIn } from "../attachments/deliverables";
import { resolveRenderer } from "../attachments/registry";
import { LightboxGalleryProvider, type LightboxImage } from "./Lightbox";
import { fromLive } from "./blocks";
import type { Folds } from "./WorkSegment";
import type { CanvasDocument, CanvasVersion } from "../canvas/model";
import { groupHistory, groupKey, lastEventAnswer, seqsOf, textOf, UserBubble, useStable, withLive, type Group } from "./ThreadUserBubble";
import { AssistantTurn, type LiveTail, type TurnEnv } from "./AssistantTurn";
import { CompactionStatus } from "./CompactionStatus";
import { NoticeRow } from "./NoticeRow";
import { OutreachTurn } from "./OutreachTurn";
import { placeNotices, type PlacedRow } from "./notices";

const RENDER_WIDGET = "render_widget";
/** From this many groups on, those further than `NEAR_END` from the end are skipped off screen. */
const DEFER_FROM = 40;
const NEAR_END = 20;
const AWAY_PX = 160;
const LOAD_PX = 800;

const NO_SUBAGENTS: Record<string, SubagentLive> = {};

interface RowProps {
  group: Group;
  env: TurnEnv;
  busy: boolean;
  /** Compaction checkpoint cutting at this group, if any. */
  checkpoint?: Checkpoint;
  /** Live compaction boundary falling directly before this group (when no persisted checkpoint covers it). */
  liveCompactedBefore?: boolean;
  /** Live compaction seq boundaries falling strictly inside this assistant turn. */
  liveCompactions?: readonly number[];
  /** Notices to show inside this assistant turn. */
  notices?: readonly SessionNotice[];
  flash: boolean;
  /** Far from the end: the browser may skip it while it is off screen. */
  deferred: boolean;
  /** It was not there when the session was opened, so it fades in. */
  fresh: boolean;
  subagents: Record<string, SubagentLive>;
  tail?: LiveTail;
  /** The latest turn: what the bot is doing, for its animated figure (#328). */
  mood?: Mood;
}

/** One user message or assistant turn. Memoized: streaming only renders the last one. */
const Row = memo(function Row({ group, env, busy, checkpoint, liveCompactedBefore, liveCompactions, notices, flash, deferred, fresh, subagents, tail, mood }: RowProps) {
  const t = useT();
  // Decided once: swapping the element later would remount everything in it.
  const [entering] = useState(fresh);
  const className = deferred ? "group deferred" : "group";
  const content = (
    <>
      {/* The cut often falls inside a turn: it is marked above the turn that holds it. */}
      {checkpoint ? (
        <div className="epoch">
          <span className="epoch-pill">
            <CompressIcon size={13} />
            <span>
              {t("history.compactedDivider", {
                lastSeq: Math.max(0, checkpoint.up_to_seq - 1),
                epoch: checkpoint.epoch,
              })}
            </span>
          </span>
        </div>
      ) : liveCompactedBefore ? (
        <div className="epoch" role="status">
          {t("ctx.compactDone")}
        </div>
      ) : null}
      {group.kind === "user" && group.msg.tag ? (
        <OutreachTurn msg={group.msg} bot={env.bot} highlighted={flash} mood={mood} onQuote={env.onQuote} />
      ) : group.kind === "user" ? (
        <UserBubble
          msg={group.msg}
          sessionId={env.sessionId}
          widgetsById={env.widgetsById}
          highlighted={flash}
          canEdit={!busy}
          branchPoint={env.branchPoints.get(group.msg.seq)}
          onSwitchBranch={env.onSwitchBranch}
          onEdit={env.onEditMessage}
          onQuote={env.onQuote}
          onOpenLibraryItem={env.onOpenLibraryItem}
        />
      ) : (
        <AssistantTurn msgs={group.msgs} env={env} busy={busy} highlighted={flash} subagents={subagents} compactions={liveCompactions} notices={notices} tail={tail} mood={mood} />
      )}
    </>
  );
  // History that was there already needs no animation machinery.
  return entering ? (
    <motion.div className={className} data-quote-message="" variants={enter} initial="hidden" animate="shown">
      {content}
    </motion.div>
  ) : (
    <div className={className} data-quote-message="">
      {content}
    </div>
  );
});

interface ThreadProps {
  detail: SessionDetail;
  live: Live;
  pendingAction?: "sending" | "approving" | null;
  toolTimes: ToolTimes;
  actions: WidgetActions;
  subagents: Record<string, SubagentLive>;
  childSessions: SessionSummary[];
  canvases?: CanvasDocument[];
  activeCanvasId?: string | null;
  onOpenCanvas?: (id: string, version?: number) => void;
  activeLibraryId?: string | null;
  onOpenLibraryItem?: (id: string) => void;
  sessionTerminals?: TerminalInfo[];
  onOpenTerminal?: (termId: string) => void;
  /** Fetches the messages before those shown; `beforeApply` runs just before they appear. */
  onLoadOlder: (beforeApply: () => void) => Promise<void>;
  onTrace: (subSessionId: string) => void;
  /** The child session open in the trace pane, if any. */
  tracing?: string | null;
  onAnswer: (callId: string, content: string) => Promise<void>;
  onStartWithMcp: (serverId: string) => Promise<void>;
  onRetry: () => Promise<void>;
  onCancelAutoRetry: () => Promise<void>;
  /** Stops what the session is doing now. */
  onStop: () => Promise<void>;
  providers?: Provider[];
  models?: string[];
  branchPoints?: Map<number, BranchPoint>;
  onEditMessage?: (seq: number, text: string, attachmentIds?: string[]) => Promise<void>;
  onRegenerate?: (seq: number, opts?: { provider?: string; model?: string }) => Promise<void>;
  onSwitchBranch?: (targetSessionId: string, forkPointSeq: number) => Promise<void>;
  onFork?: (upToSeq: number) => Promise<void>;
  /** Absent when the chat takes no more input. */
  onQuote?: (text: string) => void;
  onInspect: (turn: TurnUsage) => void;
  /** Told whether the reader has scrolled well away from the end. */
  onAway: (away: boolean) => void;
  handle?: Ref<ThreadHandle>;
  /** Above the first message: how an unattended run ended. */
  lead?: ReactNode;
  /** Below the answer to a trigger's event: what its plugin wrote back. */
  writeBack?: ReactNode;
}

export interface ThreadHandle {
  /** Scrolls to the end and follows new output again. */
  toBottom: () => void;
  /** Brings the card waiting for a decision into view and focuses it (the end if there is none). */
  toPending: () => void;
  /** Scrolls smoothly to a specific message sequence number and flashes it. */
  jumpToSeq: (seq: number) => void;
}

const NO_PROVIDERS: Provider[] = [];
const NO_MODELS: string[] = [];
const NO_BRANCH_POINTS = new Map<number, BranchPoint>();

export function Thread({ detail, live, pendingAction, toolTimes, actions, subagents, childSessions, canvases, activeCanvasId, onOpenCanvas, activeLibraryId, onOpenLibraryItem, sessionTerminals, onOpenTerminal, onLoadOlder, onTrace, tracing = null, onAnswer, onStartWithMcp, onRetry, onCancelAutoRetry, onStop, providers = NO_PROVIDERS, models = NO_MODELS, branchPoints = NO_BRANCH_POINTS, onEditMessage, onRegenerate, onSwitchBranch, onFork, onQuote, onInspect, onAway, handle, lead, writeBack }: ThreadProps) {
  // Stickers already in a chat when it opens stay still; only new ones bounce in.
  useLayoutEffect(() => quietStickers(), [detail.id]); // eslint-disable-line react-hooks/exhaustive-deps
  const t = useT();
  const box = useRef<HTMLDivElement>(null);
  const inner = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const lastTop = useRef(0);
  const [open, setOpen] = useState<Record<string, boolean>>({});
  const folds: Folds = useMemo(() => ({ open, set: (id, value) => setOpen((all) => ({ ...all, [id]: value })) }), [open]);
  const { total_count: total, oldest_seq: oldest, has_more: hasMore } = detail.history;
  const history = useMemo(() => groupHistory(detail.raw), [detail.raw]);
  const groups = useMemo(() => withLive(history, detail.raw, total, live.steps), [history, detail.raw, total, live.steps]);
  const keys = useRef(new Map<number, string>());
  const [openedAt] = useState(total);
  const results = useMemo(() => {
    const m = new Map<string, ToolResult>();
    for (const [id, r] of Object.entries(live.finishedTools)) m.set(id, r);
    for (const msg of detail.raw) for (const p of msg.content) if (p.kind === "tool_result") m.set(p.tool_call_id, p);
    return m;
  }, [detail.raw, live.finishedTools]);
  const responses = useMemo(() => responsesById(detail.raw), [detail.raw]);
  const widgetsById = useMemo(() => {
    const m = new Map<string, ReturnType<typeof asWidget>>();
    for (const msg of detail.raw)
      for (const p of msg.content) {
        if (p.kind !== "tool_call") continue;
        const ui = effectiveUiCall(p, results.get(p.id));
        if (ui.name === RENDER_WIDGET) m.set(p.id, asWidget(ui.arguments));
      }
    return m;
  }, [detail.raw, results]);
  const supersededWidgets = useMemo(() => {
    const calls: Array<{ callId: string; spec: ReturnType<typeof asWidget>; failed?: boolean }> = [];
    for (const msg of detail.raw) {
      for (const p of msg.content) {
        if (p.kind !== "tool_call") continue;
        const res = results.get(p.id);
        const ui = effectiveUiCall(p, res);
        if (ui.name === RENDER_WIDGET) {
          calls.push({ callId: p.id, spec: asWidget(ui.arguments), failed: res?.is_error });
        }
      }
    }
    for (const step of live.steps) {
      if (step.seq < total) continue;
      const parts = step.parts ?? fromLive(step).content;
      for (const p of parts) {
        if (p.kind !== "tool_call") continue;
        const ui = effectiveUiCall(p, results.get(p.id));
        if (ui.name === RENDER_WIDGET) {
          calls.push({ callId: p.id, spec: asWidget(ui.arguments) });
        }
      }
    }
    return supersededWidgetCallIds(calls);
  }, [detail.raw, live.steps, total, results]);
  const [flashSeq, setFlashSeq] = useState<number | null>(null);
  const flashTimer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(flashTimer.current), []);
  const scrollBottom = () => {
    stick.current = true;
    requestAnimationFrame(() => {
      const el = box.current;
      if (el) el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
    });
  };
  // Only refs are used, so the first closure stays valid.
  const scrollPending = () => {
    const card = box.current?.querySelector<HTMLElement>("[data-pending]");
    if (!card) return scrollBottom();
    stick.current = false;
    card.scrollIntoView({ behavior: "smooth", block: "center" });
    card.tabIndex = -1;
    card.focus({ preventScroll: true });
    // Removed first so that a second click flashes again.
    card.classList.remove("pending-flash");
    void card.offsetWidth;
    card.classList.add("pending-flash");
  };
  useImperativeHandle(handle, () => ({ toBottom: scrollBottom, toPending: scrollPending, jumpToSeq }), []);
  /** `below`: the distance to the end, if the caller has just read it. */
  const measure = useCallback(
    (below?: number) => {
      const el = box.current;
      if (el) onAway((below ?? el.scrollHeight - el.scrollTop - el.clientHeight) > AWAY_PX);
    },
    [onAway],
  );
  const actionsRef = useRef(actions);
  actionsRef.current = actions;
  // Stable, so that a new `actions` object does not render the whole history again.
  const widgetActions: WidgetActions = useMemo(
    () => ({
      respond: async (callId, type, payload) => {
        scrollBottom();
        await actionsRef.current.respond(callId, type, payload);
      },
      prompt: async (text) => {
        scrollBottom();
        await actionsRef.current.prompt(text);
      },
      compact: async () => {
        scrollBottom();
        await actionsRef.current.compact();
      },
      approve: (callId) => actionsRef.current.approve(callId),
      deny: (callId, reason) => actionsRef.current.deny(callId, reason),
    }),
    [],
  );
  const jumpToSeq = (seq: number) => {
    const el = box.current?.querySelector(`[data-msg-seq="${seq}"]`);
    if (!el) return;
    stick.current = false;
    el.scrollIntoView({ behavior: "smooth", block: "start" });
    setFlashSeq(seq);
    window.clearTimeout(flashTimer.current);
    flashTimer.current = window.setTimeout(() => setFlashSeq(null), 1600);
  };
  const pending = useMemo(() => new Set(detail.pending_approvals.map((a) => a.call.id)), [detail.pending_approvals]);
  const pendingInput = useMemo(() => new Set(detail.pending_approvals.filter((a) => a.kind === "input").map((a) => a.call.id)), [detail.pending_approvals]);
  const childByCall = useMemo(
    () => new Map(childSessions.filter((c) => c.lineage.parent_tool_call_id).map((c) => [c.lineage.parent_tool_call_id!, c.id])),
    [childSessions],
  );
  const childMsByCall = useMemo(
    () =>
      new Map(
        childSessions
          .filter((c) => c.lineage.parent_tool_call_id && c.updated_at > c.created_at)
          .map((c) => [c.lineage.parent_tool_call_id!, c.updated_at - c.created_at]),
      ),
    [childSessions],
  );
  const runningIds = live.runningTools.map((c) => c.id);
  // A plain call the model is still writing shows as working at once, and stays so through
  // the commit until it starts (or waits for approval), so its row never flips back.
  const drafting =
    detail.status === "running" || live.steps.some((step) => !step.parts)
      ? live.steps.flatMap((step) => step.drafts.filter((d) => d.light && !pending.has(d.id) && !results.has(d.id)).map((d) => d.id))
      : [];
  const running = new Set([...runningIds, ...drafting]);
  const draftBytes: Record<string, number> = {};
  for (const step of live.steps) for (const d of step.drafts) if (d.light && !step.parts && d.light.bytes > 0) draftBytes[d.id] = d.light.bytes;
  const cutMap = useMemo(() => new Map(detail.checkpoints.map((c) => [c.up_to_seq, c])), [detail.checkpoints]);
  const failure = detail.last_error ?? null;
  const streaming = live.steps.some((step) => !step.parts);
  const busy = !failure && (detail.status === "running" || streaming || running.size > 0 || !!live.waiting || !!pendingAction);

  const trace = useStable(onTrace);
  const answer = useStable(onAnswer);
  const startWithMcp = useStable(onStartWithMcp);
  const jump = useStable(jumpToSeq);
  const inspect = useStable(onInspect);
  const fork = useStable(async (upToSeq: number) => onFork?.(upToSeq));
  const edit = useStable(async (seq: number, text: string, attachmentIds?: string[]) => onEditMessage?.(seq, text, attachmentIds));
  const regen = useStable(async (seq: number, opts?: { provider?: string; model?: string }) => onRegenerate?.(seq, opts));
  const switchBr = useStable(async (targetSessionId: string, forkPointSeq: number) => onSwitchBranch?.(targetSessionId, forkPointSeq));
  const quote = useStable((text: string) => onQuote?.(text));
  const openCanvas = useStable((id: string, version?: number) => onOpenCanvas?.(id, version));
  const openLibraryItem = useStable((id: string) => onOpenLibraryItem?.(id));
  const canOpenLibrary = !!onOpenLibraryItem;
  const canvasVersionByCall = useMemo(() => {
    const m = new Map<string, { docId: string; version: CanvasVersion }>();
    for (const doc of canvases ?? []) {
      for (const v of doc.versions) {
        m.set(v.callId, { docId: doc.id, version: v });
      }
    }
    return m;
  }, [canvases]);
  const canFork = !!onFork;
  const canEdit = !!onEditMessage;
  const canRegen = !!onRegenerate;
  const canSwitch = !!onSwitchBranch;
  const canQuote = !!onQuote;
  const halted = detail.status === "halted";
  const perTurn = detail.usage.per_turn;
  // Kept by value: the detail is a new object on every refresh, and the rows should not re-render.
  const botKey = detail.bot ? JSON.stringify(detail.bot) : "";
  const bot = useMemo(() => (botKey ? (JSON.parse(botKey) as SessionBot) : undefined), [botKey]);
  const env: TurnEnv = useMemo(
    () => ({
      sessionId: detail.id,
      bot,
      workspaceRoot: detail.lineage.workspace_root,
      raw: detail.raw,
      results,
      responses,
      widgetsById,
      supersededWidgets,
      canvasVersionByCall,
      activeCanvasId,
      onOpenCanvas: openCanvas,
      activeLibraryId,
      onOpenLibraryItem: canOpenLibrary ? openLibraryItem : undefined,
      perTurn,
      pending,
      pendingInput,
      childByCall,
      childMsByCall,
      halted,
      toolTimes,
      folds,
      actions: widgetActions,
      onTrace: trace,
      tracing,
      onAnswer: answer,
      onStartWithMcp: startWithMcp,
      onJumpToSeq: jump,
      sessionTerminals,
      onOpenTerminal,
      onInspect: inspect,
      currentModel: detail.model,
      currentProviderId: detail.settings.provider_id,
      currentVendor: detail.provider === "mock" ? "mock" : (detail.provider_vendor ?? "custom"),
      providers,
      models,
      branchPoints,
      onFork: canFork ? fork : undefined,
      onEditMessage: canEdit ? edit : undefined,
      onRegenerate: canRegen ? regen : undefined,
      onSwitchBranch: canSwitch ? switchBr : undefined,
      onQuote: canQuote ? quote : undefined,
      acpAgent: detail.acp?.agent_name,
    }),
    [bot, detail.id, detail.model, detail.provider, detail.provider_vendor, detail.settings.provider_id, detail.lineage.workspace_root, detail.raw, results, responses, widgetsById, supersededWidgets, canvasVersionByCall, activeCanvasId, openCanvas, activeLibraryId, canOpenLibrary, openLibraryItem, perTurn, pending, pendingInput, childByCall, childMsByCall, halted, toolTimes, folds, widgetActions, trace, tracing, answer, startWithMcp, jump, sessionTerminals, onOpenTerminal, inspect, providers, models, branchPoints, canFork, fork, canEdit, edit, canRegen, regen, canSwitch, switchBr, canQuote, quote, detail.acp?.agent_name],
  );

  // Older messages: fetched near the top, put in front without moving what is on screen.
  const [older, setOlder] = useState<"idle" | "loading" | "failed">("idle");
  const anchor = useRef<{ el: Element; bottom: number } | null>(null);
  const loadEarlier = async () => {
    if (older === "loading") return;
    stick.current = false;
    setOlder("loading");
    try {
      await onLoadOlder(() => {
        // Hold what the reader sees: the first group in view. By its bottom edge, because the
        // oldest group may grow at its top when the page ends in the middle of its turn.
        const view = box.current;
        if (!view) return;
        const top = view.getBoundingClientRect().top;
        const el = [...view.querySelectorAll(".group")].find((g) => g.getBoundingClientRect().bottom > top);
        if (!el) return;
        view.style.overflowAnchor = "none";
        anchor.current = { el, bottom: el.getBoundingClientRect().bottom };
      });
      setOlder("idle");
    } catch {
      setOlder("failed");
    }
  };
  useLayoutEffect(() => {
    const a = anchor.current;
    const el = box.current;
    if (!a || !el) return;
    anchor.current = null;
    el.scrollTop += a.el.getBoundingClientRect().bottom - a.bottom;
    lastTop.current = el.scrollTop;
    requestAnimationFrame(() => (el.style.overflowAnchor = ""));
  }, [oldest]);

  // Follow the conversation as it grows (streaming, folding, cards loading).
  useEffect(() => {
    const el = box.current;
    if (!el || !inner.current) return;
    const observer = new ResizeObserver(() => {
      if (stick.current) el.scrollTop = el.scrollHeight;
      // Output arriving below, or a section folding, moves the end without a scroll.
      measure();
    });
    // Observe border-box so bottom padding changes (e.g. a growing composer) also keep the bottom pinned.
    observer.observe(inner.current, { box: "border-box" });
    observer.observe(el);
    return () => observer.disconnect();
  }, [measure]);

  // An `approval_diff` widget carries its own approve / decline buttons; every other pending call
  // (other widget types included, e.g. an ACP agent asking before `render_widget`) gets a card.
  const otherApprovals = detail.pending_approvals.filter(
    (a) => a.kind === "approval" && !(a.call.name === RENDER_WIDGET && !acpPreviewOf(a) && asWidget(a.call.arguments)?.widget_type === "approval_diff"),
  );
  // Subagents started by skills (`skill:` ids) have no tool call in this history: show them
  // while they run; their report arrives as a message.
  const reportsIn = new Set(detail.raw.filter((m) => m.role === "user").flatMap((m) => [...textOf(m).matchAll(/session="([^"]+)"/g)].map((x) => x[1])));
  const skillRuns = Object.entries(subagents).filter(([id, s]) => id.startsWith("skill:") && !reportsIn.has(s.subSessionId));

  const markState: MarkState = !busy ? "idle" : running.size > 0 ? "running" : "thinking";
  const mood = useBotMood(
    moodOf({
      failed: !!failure && !streaming,
      waiting: detail.pending_approvals.length > 0 || live.elicitations.length > 0,
      working: running.size > 0 || skillRuns.some(([, s]) => !s.done),
      busy,
    }),
    live.run,
  );
  const waitingText = (() => {
    const info: WaitingInfo | null = live.waiting;
    if (info) {
      const target = info.target?.trim();
      switch (info.kind) {
        case "starting_mcp":
          return target ? t("thread.waiting.startingMcp", { target }) : t("thread.waiting.startingMcpGeneric");
        case "connecting_acp":
          return target ? t("thread.waiting.connectingAcp", { target }) : t("thread.waiting.connectingAcpGeneric");
        case "reviewing_approval":
          return target ? t("thread.waiting.reviewingApproval", { target }) : t("thread.waiting.reviewingApprovalGeneric");
        case "retrying":
          return target ? t("thread.waiting.retrying", { target }) : t("thread.waiting.retryingGeneric");
      }
    }
    if (pendingAction === "sending") return t("thread.waiting.sendingMessage");
    if (pendingAction === "approving") return t("thread.waiting.submittingApproval");
    return null;
  })();
  const hasTail = otherApprovals.length > 0 || skillRuns.length > 0 || busy || !!failure || !!waitingText;
  const lastGroup = groups[groups.length - 1];
  const lastMsg = lastGroup?.kind === "assistant" ? lastGroup.msgs[lastGroup.msgs.length - 1] : undefined;
  // A completed historical assistant turn (final answer already in `detail.raw`, no tool call)
  // must not absorb the tail/spinner of a newly starting turn before the new user message lands.
  const lastTurnEnded =
    lastGroup?.kind === "assistant" &&
    !!lastMsg &&
    lastMsg.seq < total &&
    !lastMsg.streaming &&
    lastMsg.role === "assistant" &&
    !lastMsg.content.some((p) => p.kind === "tool_call") &&
    otherApprovals.length === 0 &&
    running.size === 0;
  const shown: Group[] =
    hasTail && (lastGroup?.kind !== "assistant" || lastTurnEnded)
      ? [...groups, { kind: "assistant", msgs: [] }]
      : groups;
  // Kept while only text arrives, so that the turns above are not rendered again.
  const layout = JSON.stringify(shown.map((g) => ({ kind: g.kind, seqs: seqsOf(g) })));
  const placed = useMemo(() => placeNotices(JSON.parse(layout) as PlacedRow[], detail.notices, oldest), [layout, detail.notices, oldest]);
  const noticeRows = (row: number) => (placed.after.get(row) ?? []).map((n) => <NoticeRow key={n.id} notice={n} folds={folds} />);
  // Steps that belong to the turn in progress but have no place in its history yet.
  const extra = (
    <>
      {waitingText && (
        <div className="thread-waiting" role="status" aria-live="polite">
          <span className="thread-waiting-dot" aria-hidden="true" />
          <span>{waitingText}</span>
        </div>
      )}
      {live.elicitations.length > 0 && <McpQuestions sessionId={detail.id} items={live.elicitations} />}
      {skillRuns.length > 0 && (
        <SubagentTimeline
          entries={skillRuns.map(([id, s]) => ({
            id,
            agent: agentName(t, s.profile),
            task: childSessions.find((c) => c.id === s.subSessionId)?.title ?? t("subagent.skillRunning"),
            live: s,
            subSessionId: s.subSessionId,
          }))}
          tracing={tracing}
          onTrace={onTrace}
        />
      )}
      {failure && !streaming && (
        <motion.div variants={enter} initial="hidden" animate="shown">
          <LoopErrorCard error={failure} onRetry={onRetry} onCancelAuto={onCancelAutoRetry} />
        </motion.div>
      )}
    </>
  );

  const scrollRaf = useRef<number | null>(null);
  const loadOlderRef = useRef({ hasMore, older, loadEarlier });
  loadOlderRef.current = { hasMore, older, loadEarlier };
  useEffect(() => () => {
    if (scrollRaf.current !== null) cancelAnimationFrame(scrollRaf.current);
  }, []);

  const handleScroll = useCallback(() => {
    if (scrollRaf.current !== null) return;
    scrollRaf.current = requestAnimationFrame(() => {
      scrollRaf.current = null;
      const el = box.current;
      if (!el) return;
      const { scrollTop, scrollHeight, clientHeight } = el;
      const below = scrollHeight - scrollTop - clientHeight;
      // Only a move upwards is the reader's; a growing page must not stop the following.
      if (scrollTop < lastTop.current - 1) stick.current = false;
      if (below < 60) stick.current = true;
      lastTop.current = scrollTop;
      measure(below);
      // After a failure only the button tries again.
      const { hasMore: more, older: state, loadEarlier: load } = loadOlderRef.current;
      if (more && state === "idle" && !stick.current && scrollTop < LOAD_PX) void load();
    });
  }, [measure]);

  // All inline images across the loaded history, so the lightbox can step between messages.
  const galleryImages = useMemo<LightboxImage[]>(() => {
    const out: LightboxImage[] = [];
    const seen = new Set<string>();
    const push = (img: LightboxImage) => {
      const key = imageKey(img.url);
      if (seen.has(key)) return;
      seen.add(key);
      out.push(img);
    };
    for (const msg of detail.raw) {
      for (const img of imagesOf(msg.content)) {
        push({ url: attachmentUrl(img.attachment_id), filename: img.filename, width: img.width, height: img.height });
      }
      for (const p of msg.content) {
        if (p.kind === "text" && msg.role === "assistant") {
          for (const img of markdownImages(p.text)) push({ url: img.url, filename: imageName(img) });
        }
        if (p.kind !== "tool_result") continue;
        for (const img of p.images ?? []) {
          if (img.type === "attachment") {
            push({ url: attachmentUrl(img.attachment_id), filename: img.filename, width: img.width, height: img.height });
          }
        }
        const direct = parseDelivered(p.content);
        const candidates = direct ? [direct] : referencesIn(p.content);
        for (const file of candidates) {
          if (file.display === "card") continue;
          if (resolveRenderer(file.mime_type, file.filename).preview !== "image") continue;
          push({ url: attachmentUrl(file.attachment_id), filename: file.filename, width: file.width, height: file.height });
        }
      }
    }
    return out;
  }, [detail.raw]);

  return (
    <LightboxGalleryProvider images={galleryImages}>
    <WidgetShareContext.Provider value={detail.id}>
      <div
        className="thread"
        ref={box}
        onScroll={handleScroll}
      >
      <div className="thread-inner" ref={inner}>
        {hasMore && (
          <button type="button" className="btn ghost sm load-earlier" disabled={older === "loading"} onClick={() => void loadEarlier()}>
            {t(older === "loading" ? "thread.loadingEarlier" : older === "failed" ? "thread.loadEarlierFailed" : "thread.loadEarlier")}
          </button>
        )}
        {!hasMore && lead}
        {(() => {
          // Anchor each live compaction at its `up_to_index` boundary (excluding cuts already
          // represented by a persisted checkpoint). Cuts past the last rendered message stay at
          // the bottom of the thread until the next message arrives.
          const liveCuts = live.compactions.filter((c) => c > 0 && !cutMap.has(c));
          const lastRenderedSeq = shown.reduce((max, g) => {
            const s = seqsOf(g);
            return s.length > 0 ? Math.max(max, s[s.length - 1]) : max;
          }, -1);
          let prevLastSeq = -1;
          const answered = writeBack ? lastEventAnswer(shown) : -1;
          // Not always the last row: a message may have been stopped before its answer began.
          const stageRow = shown.reduce((last, g, i) => (g.kind === "assistant" || g.msg.tag ? i : last), -1);
          const rows = shown.flatMap((g, i) => {
            const isLast = i === shown.length - 1;
            const seqs = seqsOf(g);
            const firstSeq = seqs[0] ?? total;
            const lastSeq = seqs.length > 0 ? seqs[seqs.length - 1] : firstSeq;
            const beforeCut = liveCuts.some((c) => c > prevLastSeq && c <= firstSeq);
            const insideCuts = g.kind === "assistant" && seqs.length > 0
              ? liveCuts.filter((c) => c > firstSeq && c <= lastSeq)
              : [];
            if (seqs.length > 0) prevLastSeq = lastSeq;
            const spawns = g.kind === "assistant" && g.msgs.some((m) => m.content.some((p) => p.kind === "tool_call" && (p.name === "spawn_subagent" || p.name === "spawn_acp_subagent" || p.name.startsWith("codex_subagent:"))));
            const row = (
              <Row
                key={groupKey(keys.current, g, total)}
                group={g}
                env={env}
                busy={busy}
                checkpoint={seqs.map((s) => cutMap.get(s)).find((c): c is Checkpoint => c !== undefined)}
                liveCompactedBefore={beforeCut}
                liveCompactions={insideCuts.length > 0 ? insideCuts : undefined}
                notices={placed.inside.get(i)}
              flash={flashSeq != null && seqs.includes(flashSeq)}
              deferred={shown.length >= DEFER_FROM && i < shown.length - NEAR_END}
              fresh={(seqs[0] ?? total) >= openedAt}
              subagents={spawns ? subagents : NO_SUBAGENTS}
              mood={i === stageRow ? mood : undefined}
              tail={
                isLast && g.kind === "assistant"
                  ? {
                      mark: markState,
                      working: busy,
                      approvals: otherApprovals,
                      running,
                      draftBytes,
                      outputs: live.toolOutputs,
                      extra,
                      liveTps: liveStepTokensPerSec(live.steps.find((s) => !s.parts)),
                    }
                  : undefined
              }
              />
            );
            const own = noticeRows(i);
            return i === answered ? [row, ...own, <Fragment key="write-back">{writeBack}</Fragment>] : [row, ...own];
          });
          const hasTrailingCompaction = liveCuts.some((c) => c > lastRenderedSeq && !(shown[shown.length - 1]?.kind === "assistant" && seqsOf(shown[shown.length - 1]).length === 0 && c <= total));
          return (
            <>
              {noticeRows(-1)}
              {rows}
              <CompactionStatus key={detail.id} compaction={live.compaction} external={!!detail.acp} onStop={onStop} />
              {hasTrailingCompaction && !live.compacting && (
                <div className="epoch" role="status">
                  {t("ctx.compactDone")}
                </div>
              )}
            </>
          );
        })()}
      </div>
    </div>
    </WidgetShareContext.Provider>
    </LightboxGalleryProvider>
  );
}
