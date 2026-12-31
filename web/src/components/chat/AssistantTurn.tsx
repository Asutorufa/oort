import { Fragment, useMemo, type ReactNode } from "react";
import type { Mood } from "../../lib/botStage";
import { StickerView } from "../stickers/Sticker";
import { hasMarker, segments as stickerSegments } from "../stickers/markers";
import type { BranchPoint, PendingApproval, Provider, RawMessage, SessionBot, SessionNotice, TerminalInfo, ToolResult, TurnUsage, Vendor } from "../../api/types";
import type { MarkState } from "../../brand/OortMark";
import type { Live, SubagentLive, ToolTimes } from "../../hooks/useSessionStream";
import { asWidget, responsesById, type WidgetActions } from "../../widgets/protocol";
import { Widget, WidgetPlaceholder } from "../../widgets/WidgetRegistry";
import { Markdown } from "./LazyMarkdown";
import { entryOfCall, SubagentTimeline } from "./SubagentTimeline";
import { MessageImages } from "./MessageImages";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { foldingCard } from "../../lib/motion";
import { ApprovalCard, AskUserCard, McpConfiguredCard } from "./ToolCards";
import { PluginCallCards } from "./plugins/PluginCallCards";
import { SavePluginCard } from "./plugins/SavePluginCard";
import { SaveBotCard, SavedBotCards } from "./plugins/SaveBotCard";
import { RememberedChips } from "./plugins/RememberedChips";
import { AcpApprovalCard, acpPreviewOf } from "./AcpApprovalCard";
import { useI18n } from "../../i18n";
import { formatTpsNumber, turnTokensPerSec } from "../../lib/tokensPerSec";
import { CitationBar, ServerToolLine } from "./Citations";
import { collectTurnCitations } from "./citations";
import { BranchIcon } from "../../brand/Icons";
import { BranchSwitcher, RegenerateSplitButton } from "./BranchControls";
import { IconAction, MessageActions } from "./MessageActions";
import { effectiveUiCall } from "../../lib/toolCall";
import { Attachments } from "../attachments/Attachments";
import { isMcpTool, parseDelivered, referencesIn } from "../attachments/deliverables";
import { buildBlocks, groupSubagents, segments, type SourceMessage, type TurnBlock } from "./blocks";
import { PlanCard } from "./plan/PlanCard";
import { WorkSegment, type Folds } from "./WorkSegment";
import { CanvasCard } from "../canvas/CanvasCard";
import type { CanvasVersion } from "../canvas/model";
import { textOf, Turn, turnMarkdown } from "./ThreadUserBubble";
import { NoticeRow } from "./NoticeRow";
import { parseSaveLibraryToolResult } from "../../lib/libraryChat";

/** The `gap` of `.assistant-body`. */
const BODY_GAP = 12;
const NO_APPROVALS: PendingApproval[] = [];

/** What turns share. It changes with the history and the session, never with a delta. */
export interface TurnEnv {
  sessionId: string;
  /** The Named Bot answering (#256): its face and name head each reply. */
  bot?: SessionBot;
  workspaceRoot?: string | null;
  raw: RawMessage[];
  results: Map<string, ToolResult>;
  responses: ReturnType<typeof responsesById>;
  widgetsById: Map<string, ReturnType<typeof asWidget>>;
  supersededWidgets: Set<string>;
  canvasVersionByCall: Map<string, { docId: string; version: CanvasVersion }>;
  activeCanvasId?: string | null;
  onOpenCanvas?: (id: string, version?: number) => void;
  activeLibraryId?: string | null;
  onOpenLibraryItem?: (id: string) => void;
  perTurn: TurnUsage[];
  pending: Set<string>;
  pendingInput: Set<string>;
  childByCall: Map<string, string>;
  /** How long each child session ran, by the call that started it (history has no live timers). */
  childMsByCall: Map<string, number>;
  halted: boolean;
  toolTimes: ToolTimes;
  folds: Folds;
  actions: WidgetActions;
  onTrace: (subSessionId: string) => void;
  /** The child session open in the trace pane, if any. */
  tracing?: string | null;
  onAnswer: (callId: string, content: string) => Promise<void>;
  onStartWithMcp: (serverId: string) => Promise<void>;
  onJumpToSeq: (seq: number) => void;
  sessionTerminals?: TerminalInfo[];
  onOpenTerminal?: (termId: string) => void;
  onInspect: (turn: TurnUsage) => void;
  currentModel: string;
  currentProviderId?: string;
  currentVendor: Vendor | "mock";
  providers: Provider[];
  models: string[];
  branchPoints: Map<number, BranchPoint>;
  onFork?: (upToSeq: number) => Promise<void>;
  onEditMessage?: (seq: number, text: string, attachmentIds?: string[]) => Promise<void>;
  onRegenerate?: (seq: number, opts?: { provider?: string; model?: string }) => Promise<void>;
  onSwitchBranch?: (targetSessionId: string, forkPointSeq: number) => Promise<void>;
  onQuote?: (text: string) => void;
  /** The ACP agent driving the session (#118): its permission requests get their own card. */
  acpAgent?: string | null;
}

/** What only the last turn has while it is in progress. */
export interface LiveTail {
  mark: MarkState;
  working: boolean;
  approvals: PendingApproval[];
  running: Set<string>;
  /** Argument bytes written so far, for plain calls the model is still writing. */
  draftBytes: Record<string, number>;
  outputs: Live["toolOutputs"];
  extra: ReactNode;
  liveTps: number | null;
}

const NO_RUNNING: Set<string> = new Set();
const NO_OUTPUTS: Live["toolOutputs"] = {};

export function AssistantTurn({ msgs, env, busy, highlighted, subagents, compactions, notices, tail, mood }: { msgs: SourceMessage[]; env: TurnEnv; busy: boolean; highlighted?: boolean; subagents: Record<string, SubagentLive>; compactions?: readonly number[]; notices?: readonly SessionNotice[]; tail?: LiveTail; mood?: Mood }) {
  const { t, fmt } = useI18n();
  const { results, actions } = env;
  const running = tail?.running ?? NO_RUNNING;
  const working = !!tail?.working;
  const approvals = tail?.approvals ?? NO_APPROVALS;
  // `MotionConfig reducedMotion` only stops transforms; height needs asking for.
  const folding = foldingCard(BODY_GAP, !!useReducedMotion());
  const userTextsAfter = (seq: number) => env.raw.filter((m) => m.role === "user" && m.seq > seq).map(textOf);

  const renderBlock = (b: Exclude<TurnBlock, { type: "thinking" | "tool_group" | "subagent" }>) => {
    switch (b.type) {
      case "text":
        return (
          <div className="text-block-wrap">
            {b.text.trim() &&
              (hasMarker(b.text) ? (
                stickerSegments(b.text, b.status === "streaming").map((seg, i) =>
                  seg.kind === "sticker" ? (
                    <StickerView key={`st-${i}`} pack={seg.pack} id={seg.id} bounce className="sticker-assistant" />
                  ) : (
                    <div key={`tx-${i}`} data-quote-content="">
                      <Markdown text={seg.text} streaming={b.status === "streaming"} />
                    </div>
                  ),
                )
              ) : (
                <div data-quote-content="">
                  <Markdown text={b.text} streaming={b.status === "streaming"} />
                </div>
              ))}
          </div>
        );
      case "server_tool":
        return <ServerToolLine block={b} />;
      case "images":
        return <MessageImages images={b.images} />;
      case "compaction":
        return (
          <div className="epoch" role="status">
            {t("ctx.compactDone")}
          </div>
        );
      case "notice":
        return <NoticeRow notice={b.notice} folds={env.folds} />;
      case "file": {
        const file = parseDelivered(results.get(b.call.id)?.content ?? "");
        return file && <Attachments files={[file]} />;
      }
      case "ask_user":
        return <AskUserCard call={b.call} pending={env.pendingInput.has(b.call.id)} result={results.get(b.call.id)} onAnswer={(c) => env.onAnswer(b.call.id, c)} onSkip={() => actions.deny(b.call.id, "Skipped by user")} />;
      case "plan":
        return <PlanCard call={b.call} result={results.get(b.call.id)} streaming={b.streaming} />;
      case "mcp_configured":
        return <McpConfiguredCard result={results.get(b.call.id)!} onStart={env.onStartWithMcp} />;
      case "canvas": {
        const res = results.get(b.call.id);
        if (res?.is_error) return null;
        const entry = env.canvasVersionByCall.get(b.call.id);
        if (!entry) return null;
        const { docId, version } = entry;
        return (
          <CanvasCard
            title={version.title}
            kind={version.kind}
            version={version.version}
            patched={version.patched}
            streaming={version.streaming}
            active={env.activeCanvasId === docId}
            onOpen={() => env.onOpenCanvas?.(docId, version.version)}
          />
        );
      }
      case "library": {
        const res = results.get(b.call.id);
        if (!res || res.is_error) return null;
        const parsed = parseSaveLibraryToolResult(res.content);
        if (!parsed) return null;
        return (
          <CanvasCard
            title={parsed.title}
            kind={parsed.kind ?? "markdown"}
            version={parsed.version ?? 1}
            patched={parsed.updated}
            active={env.activeLibraryId === parsed.id}
            onOpen={() => env.onOpenLibraryItem?.(parsed.id)}
          />
        );
      }
      case "widget": {
        if (env.supersededWidgets.has(b.call.id)) return null;
        const res = results.get(b.call.id);
        const spec = asWidget(effectiveUiCall(b.call, res).arguments);
        const list = env.responses.get(b.call.id) ?? [];
        // Failed render_widget calls (validation errors) were never displayed; don't render broken cards.
        // Exception: `approval_diff` uses `is_error: true` to indicate the user declined the approval.
        if (res?.is_error && spec?.widget_type !== "approval_diff") return null;
        // Still streaming, or an ACP agent's call whose canonical arguments come with its result.
        if (!spec && (b.streaming || !res)) return <WidgetPlaceholder />;
        return spec ? (
          <Widget
            id={b.call.id}
            spec={spec}
            response={list[list.length - 1]}
            responses={list}
            pendingApproval={env.pending.has(b.call.id)}
            result={res}
            laterUserTexts={userTextsAfter(b.seq)}
            actions={actions}
            disabled={env.halted || b.streaming}
            streaming={b.streaming}
            onJumpToSeq={env.onJumpToSeq}
          />
        ) : null;
      }
    }
  };

  const succeeded = (id: string) => results.get(id)?.is_error === false;
  const list = groupSubagents(segments(buildBlocks(msgs, succeeded, compactions, notices)));
  const turnCitations = useMemo(() => collectTurnCitations(msgs), [msgs]);
  const lastRaw = [...msgs].reverse().find((m) => !m.streaming);
  const seqs = new Set(msgs.map((m) => m.seq));
  // A turn with tools makes several model calls: the last one wrote the answer.
  const usage = [...env.perTurn].reverse().find((u) => seqs.has(u.seq));

  const firstSeq = msgs[0]?.seq;
  const turnBranchPoint = firstSeq != null ? env.branchPoints.get(firstSeq) : undefined;

  return (
    <Turn state={tail?.mark ?? "idle"} seq={firstSeq} highlighted={highlighted} bot={env.bot} mood={mood}>
      {list.map((seg, i) => {
        if (seg.kind === "subagents")
          return (
            <SubagentTimeline
              key={seg.id}
              entries={seg.blocks.map((b) => entryOfCall(t, b.call, subagents[b.call.id], results.get(b.call.id), env.childByCall.get(b.call.id), env.toolTimes[b.call.id]?.ms ?? env.childMsByCall.get(b.call.id)))}
              tracing={env.tracing}
              onTrace={env.onTrace}
            />
          );
        if (seg.kind === "block") return <Fragment key={seg.id}>{renderBlock(seg.block)}</Fragment>;
        const active =
          (working && i === list.length - 1 && approvals.length === 0) ||
          seg.items.some((b) => (b.type === "thinking" ? b.status === "streaming" : b.calls.some((c) => running.has(c.id))));
        // Files that MCP tools returned stay in sight when their calls are folded away.
        const files = seg.items.flatMap((b) =>
          b.type === "tool_group" ? b.calls.flatMap((c) => (isMcpTool(c.name) || env.acpAgent ? referencesIn(results.get(c.id)?.content ?? "") : [])) : [],
        );
        return (
          <Fragment key={seg.id}>
            <WorkSegment
              id={seg.id}
              items={seg.items}
              active={active}
              tools={{ sessionId: env.sessionId, results, running, awaitingApproval: env.pending, draftBytes: tail?.draftBytes, times: env.toolTimes, liveOutputs: tail?.outputs ?? NO_OUTPUTS, onJumpToSeq: env.onJumpToSeq, onPrompt: env.actions.prompt, terminals: env.sessionTerminals, onOpenTerminal: env.onOpenTerminal }}
              folds={env.folds}
            />
            <PluginCallCards calls={seg.items.flatMap((b) => (b.type === "tool_group" ? b.calls : []))} results={results} />
            <SavedBotCards calls={seg.items.flatMap((b) => (b.type === "tool_group" ? b.calls : []))} results={results} />
            <RememberedChips calls={seg.items.flatMap((b) => (b.type === "tool_group" ? b.calls : []))} results={results} />
            <Attachments files={files} />
          </Fragment>
        );
      })}
      {/* Apart from the blocks, so that an answered card can fold away instead of vanishing. */}
      <AnimatePresence initial={false}>
        {approvals.map((pending) => (
          <motion.div key={pending.call.id} variants={folding} initial="closed" animate="open" exit="closed">
            {acpPreviewOf(pending) ? (
              <AcpApprovalCard pending={pending} agent={env.acpAgent ?? "ACP"} onAnswer={env.onAnswer} />
            ) : pending.preview?.kind === "bot" ? (
              <SaveBotCard
                pending={pending}
                preview={pending.preview}
                onApprove={() => actions.approve(pending.call.id)}
                onDeny={(reason) => actions.deny(pending.call.id, reason)}
              />
            ) : pending.preview?.kind === "plugin" ? (
              <SavePluginCard
                pending={pending}
                preview={pending.preview}
                onApprove={() => actions.approve(pending.call.id)}
                onDeny={(reason) => actions.deny(pending.call.id, reason)}
              />
            ) : (
              <ApprovalCard
                pending={pending}
                workspaceRoot={env.workspaceRoot}
                onApprove={() => actions.approve(pending.call.id)}
                onDeny={(reason) => actions.deny(pending.call.id, reason)}
              />
            )}
          </motion.div>
        ))}
      </AnimatePresence>
      {tail?.extra}
      {turnCitations.length > 0 && <CitationBar citations={turnCitations} />}
      {working && tail?.liveTps != null && (
        <div className="msg-live-speed">≈ {formatTpsNumber(tail.liveTps, fmt.number)} tok/s</div>
      )}
      {/* The turn in progress gets its actions once it is done; earlier ones keep theirs. */}
      {!working && approvals.length === 0 && lastRaw && (() => {
        const tps = turnTokensPerSec(usage);
        return (
          <div className="msg-actions assistant-actions">
            <div className="msg-actions-main">
              {turnBranchPoint && env.onSwitchBranch && (
                <BranchSwitcher point={turnBranchPoint} disabled={busy} onSwitch={env.onSwitchBranch} />
              )}
              <MessageActions iconOnly text={turnMarkdown(msgs)} onQuote={env.onQuote} onInspect={usage && (() => env.onInspect(usage))} />
              {!busy && env.onFork && (
                <IconAction label={t("thread.forkHere")} onClick={() => void env.onFork?.(lastRaw.seq + 1)}>
                  <BranchIcon size={16} />
                </IconAction>
              )}
              {!busy && env.onRegenerate && (
                <>
                  <span className="msg-actions-sep" aria-hidden="true" />
                  <RegenerateSplitButton
                    currentModel={env.currentModel}
                    currentProviderId={env.currentProviderId}
                    currentVendor={env.currentVendor}
                    providers={env.providers}
                    models={env.models}
                    disabled={busy}
                    onRegenerate={(opts) => env.onRegenerate!(lastRaw.seq, opts)}
                  />
                </>
              )}
            </div>
            {usage && tps != null && (
              <button
                type="button"
                className="msg-speed"
                onClick={() => env.onInspect(usage)}
                title={usage.server_tool_calls ? t("turn.speedServerToolHint") : t("debug.inspectTurn")}
              >
                {formatTpsNumber(tps, fmt.number)} t/s
              </button>
            )}
          </div>
        );
      })()}
    </Turn>
  );
}
