import { Fragment, memo, useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type Ref } from "react";
import { StickerView, quietStickers } from "../stickers/Sticker";
import { hasMarker, segments as stickerSegments } from "../stickers/markers";
import { attachmentUrl } from "../../api";
import type { BranchPoint, Checkpoint, PendingApproval, Provider, RawMessage, SessionDetail, TerminalInfo, SessionSummary, ToolResult, TurnUsage, Vendor, WaitingInfo } from "../../api/types";
import { OortMark, type MarkState } from "../../brand/OortMark";
import type { Live, SubagentLive, ToolTimes } from "../../hooks/useSessionStream";
import { asWidget, parseResponse, responsesById, supersededWidgetCallIds, type WidgetActions } from "../../widgets/protocol";
import { Widget, WidgetPlaceholder } from "../../widgets/WidgetRegistry";
import { Markdown } from "./LazyMarkdown";
import { RowCard, SubagentCard } from "./SubagentCard";
import { LoopErrorCard } from "./LoopErrorCard";
import { documentsOf, imagesOf, MessageDocuments, MessageImages } from "./MessageImages";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { enter, foldingCard } from "../../lib/motion";
import { ApprovalCard, AskUserCard, McpConfiguredCard } from "./ToolCards";
import { AcpApprovalCard, acpPreviewOf } from "./AcpApprovalCard";
import { useI18n, useT } from "../../i18n";
import { formatTpsNumber, liveStepTokensPerSec, turnTokensPerSec } from "../../lib/tokensPerSec";
import { CitationBar, ServerToolLine } from "./Citations";
import { collectTurnCitations } from "./citations";
import { QuoteCard } from "./Quotes";
import { BranchIcon, CompressIcon } from "../../brand/Icons";
import { BranchSwitcher, RegenerateSplitButton } from "./BranchControls";
import { IconAction, MessageActions } from "./MessageActions";
import { splitQuotes } from "../../lib/quote";
import { effectiveUiCall } from "../../lib/toolCall";
import { Attachments } from "../attachments/Attachments";
import { isMcpTool, parseDelivered, referencesIn } from "../attachments/deliverables";
import { resolveRenderer } from "../attachments/registry";
import { LightboxGalleryProvider, type LightboxImage } from "./Lightbox";
import { buildBlocks, fromLive, fromRaw, segments, type SourceMessage, type TurnBlock } from "./blocks";
import { WorkSegment, type Folds } from "./WorkSegment";
import { CanvasCard } from "../canvas/CanvasCard";
import type { CanvasDocument, CanvasVersion } from "../canvas/model";

const RENDER_WIDGET = "render_widget";
/** The `gap` of `.assistant-body`. */
const BODY_GAP = 12;
const NO_APPROVALS: PendingApproval[] = [];
/** From this many groups on, those further than `NEAR_END` from the end are skipped off screen. */
const DEFER_FROM = 40;
const NEAR_END = 20;

/** One user message, or one assistant turn (assistant + tool messages until the next user). */
type Group = { kind: "user"; msg: RawMessage } | { kind: "assistant"; msgs: SourceMessage[] };

function groupHistory(raw: RawMessage[]): Group[] {
  const out: Group[] = [];
  for (const m of raw) {
    const last = out[out.length - 1];
    if (m.role === "user") out.push({ kind: "user", msg: m });
    else if (last?.kind === "assistant") last.msgs.push(fromRaw(m));
    else out.push({ kind: "assistant", msgs: [fromRaw(m)] });
  }
  return out;
}

/**
 * Appends the steps still streaming. Only the group they land in is copied, so every group
 * before it keeps its identity across deltas and is not rendered again.
 */
function withLive(history: Group[], raw: RawMessage[], total: number, steps: Live["steps"]): Group[] {
  const out = [...history];
  let copied: Group | undefined;
  const tail = raw[raw.length - 1];
  const turnEnded = tail?.role === "assistant" && !tail.content.some((p) => p.kind === "tool_call");
  for (const step of steps) {
    // Already in the snapshot.
    if (step.seq < total) continue;
    const last = out[out.length - 1];
    // A new user message is on its way: do not attach its reply to the previous turn.
    const split = step.seq > total && turnEnded;
    if (last?.kind === "assistant" && (!split || last === copied)) {
      const next: Group = { kind: "assistant", msgs: [...last.msgs, fromLive(step)] };
      out[out.length - 1] = copied = next;
    } else {
      copied = { kind: "assistant", msgs: [fromLive(step)] };
      out.push(copied);
    }
  }
  return out;
}

const seqsOf = (g: Group) => (g.kind === "user" ? [g.msg.seq] : g.msgs.map((m) => m.seq));

/**
 * Keys that survive an older page: it can add messages to the front of the first turn, so a
 * group keeps the key any of its messages already had. `next` is the seq an empty turn will get.
 */
function groupKey(known: Map<number, string>, g: Group, next: number): string {
  if (g.kind === "user") return `u${g.msg.seq}`;
  const seqs = seqsOf(g);
  const key = seqs.map((s) => known.get(s)).find((k) => k !== undefined) ?? `a${seqs[0] ?? next}`;
  for (const s of seqs) known.set(s, key);
  return key;
}

/** A function whose identity never changes but that always calls the latest version. */
function useStable<A extends unknown[], R>(fn: (...args: A) => R): (...args: A) => R {
  const ref = useRef(fn);
  ref.current = fn;
  return useCallback((...args: A) => ref.current(...args), []);
}

const textOf = (m: RawMessage) => m.content.map((p) => (p.kind === "text" ? p.text : "")).join("");

/** The Markdown of a turn's answer: its text blocks only, no thinking, tool calls or widgets. */
const turnMarkdown = (msgs: SourceMessage[]) =>
  msgs
    .filter((m) => m.role === "assistant" && !m.streaming)
    .flatMap((m) => m.content.flatMap((p) => (p.kind === "text" && p.text.trim() ? [p.text.trim()] : [])))
    .join("\n\n");

/** How far from the end (px) before the way back is offered. */
const AWAY_PX = 160;
/** How close to the top (px) before older messages are fetched. */
const LOAD_PX = 800;

// ----- user bubbles --------------------------------------------------------------------------

const SKILL_BLOCK = /<(?:active_skill|skill) name="([^"]+)">[\s\S]*?<\/(?:active_skill|skill)>\s*|<skill_already_loaded name="([^"]+)" \/>\s*/g;
const REPORT_BLOCK = /<subagent_result skill="([^"]+)"([^>]*)>\n?([\s\S]*?)\n?<\/subagent_result>\s*/g;
const MENTION_BLOCK = /<referenced_file path="([^"]+)">[\s\S]*?<\/referenced_file>\s*/g;

/** Splits a user message into attached skills, referenced files, delegated-skill reports and the typed text. */
function parseUserText(text: string) {
  const skills: string[] = [];
  const mentions: string[] = [];
  const reports: { skill: string; error: boolean; body: string }[] = [];
  let rest = text.replace(REPORT_BLOCK, (_m, skill: string, attrs: string, body: string) => {
    reports.push({ skill, error: attrs.includes('error="true"'), body });
    return "";
  });
  rest = rest.replace(MENTION_BLOCK, (_m, path: string) => {
    mentions.push(path);
    return "";
  });
  rest = rest.replace(SKILL_BLOCK, (_m, a?: string, b?: string) => {
    skills.push((a ?? b)!);
    return "";
  });
  return { skills, mentions, reports, rest: rest.trim() };
}

function SkillReport({ skill, error, body }: { skill: string; error: boolean; body: string }) {
  const t = useT();
  return (
    <RowCard state={error ? "error" : "done"} title={`/${skill}`} subject={t("thread.skillReport")} meta={error ? t("common.error") : undefined}>
      <div className="rowcard-section">
        <div className="rowcard-label">{error ? t("common.error") : t("thread.result")}</div>
        <Markdown text={body} />
      </div>
    </RowCard>
  );
}

/**
 * One assistant turn: the brand mark appears once at the top, and every step of the turn
 * (thinking, tools, subagents, approvals, the answer) stacks in a single column next to it.
 * The mark turns while the agent works.
 */
function Turn({ mark = true, state = "idle", seq, highlighted, children }: { mark?: boolean; state?: MarkState; seq?: number; highlighted?: boolean; children: ReactNode }) {
  const t = useT();
  const working = state !== "idle";
  return (
    <div className={`row-assistant ${working ? "live" : ""} ${highlighted ? "msg-flash" : ""}`} data-msg-seq={seq}>
      <div className="avatar" role={working ? "status" : undefined} aria-label={working ? t("thread.waiting") : undefined}>
        {mark && <OortMark size={18} state={state} />}
      </div>
      <div className="assistant-body">{children}</div>
    </div>
  );
}

function firstRowSummary(row: Record<string, unknown> | undefined, spec?: { data?: Record<string, unknown> }): string {
  if (!row || typeof row !== "object") return "";
  const cols = Array.isArray(spec?.data?.columns) ? (spec.data.columns as Array<{ key?: string }>) : [];
  for (const c of cols) {
    if (!c.key) continue;
    const v = row[c.key];
    if (v != null && String(v).trim()) {
      const s = String(v).trim();
      return s.length > 32 ? `${s.slice(0, 31)}…` : s;
    }
  }
  for (const v of Object.values(row)) {
    if (v != null && (typeof v === "string" || typeof v === "number") && String(v).trim()) {
      const s = String(v).trim();
      return s.length > 32 ? `${s.slice(0, 31)}…` : s;
    }
  }
  return "";
}

const UserBubble = memo(function UserBubble({
  msg,
  widgetsById,
  highlighted,
  canEdit,
  branchPoint,
  onSwitchBranch,
  onEdit,
  onQuote,
}: {
  msg: RawMessage;
  widgetsById: Map<string, ReturnType<typeof asWidget>>;
  highlighted?: boolean;
  canEdit: boolean;
  branchPoint?: BranchPoint;
  onSwitchBranch?: (targetSessionId: string, forkPointSeq: number) => Promise<void>;
  onEdit?: (seq: number, newText: string) => Promise<void>;
  onQuote?: (text: string) => void;
}) {
  const t = useT();
  const [editing, setEditing] = useState(false);
  // Filled from the message when editing starts.
  const [draft, setDraft] = useState("");
  const [saving, setSaving] = useState(false);
  const text = textOf(msg);
  const resp = parseResponse(text);
  if (resp) {
    const spec = widgetsById.get(resp.id) ?? undefined;
    const what = spec?.title;
    let label: string;
    if (resp.type === "interactive_form") {
      label = t("thread.formAnswered");
    } else if (resp.type === "data_table") {
      const payload = (resp.payload && typeof resp.payload === "object" ? resp.payload : {}) as {
        action?: string;
        action_label?: string;
        row?: Record<string, unknown>;
        rows?: Record<string, unknown>[];
      };
      const rowActions = Array.isArray(spec?.data?.row_actions) ? (spec.data.row_actions as Array<{ id?: string; label?: string }>) : [];
      const actionLabel =
        payload.action_label ||
        rowActions.find((a) => a.id === payload.action)?.label ||
        payload.action ||
        t("thread.tableAction");
      if (Array.isArray(payload.rows) && payload.rows.length > 1) {
        label = t("thread.tableChoseBatch", { action: actionLabel, count: payload.rows.length });
      } else {
        const targetRow = payload.row ?? (Array.isArray(payload.rows) ? payload.rows[0] : undefined);
        const summary = firstRowSummary(targetRow, spec);
        label = summary ? t("thread.tableChoseDetail", { action: actionLabel, summary }) : t("thread.tableChose", { action: actionLabel });
      }
    } else if (resp.type === "quiz") {
      const p = (resp.payload ?? {}) as { score?: number; total?: number };
      label = t("thread.quizAnswered", { score: p.score ?? 0, total: p.total ?? 0 });
    } else if (resp.type === "interactive_diagram") {
      label = t("thread.askedPart", { part: String((resp.payload as { label?: unknown } | null)?.label ?? "") });
    } else if (resp.type === "metrics_chart") {
      label = t("thread.valuesSent");
    } else {
      label = t("thread.cardResponded");
    }
    return (
      <div className="row-user" data-msg-seq={msg.seq}>
        <div className={`bubble user response ${highlighted ? "msg-flash" : ""}`} title={text}>
          {label}
          {what && <span className="muted"> · {what}</span>}
        </div>
      </div>
    );
  }
  const { skills, mentions, reports, rest } = parseUserText(text);
  // Leading blockquotes are the excerpts the message replies to.
  const { quotes, body } = splitQuotes(rest);
  // Sticker lines (#45) leave the bubble and show below it.
  const segs = hasMarker(body) ? stickerSegments(body) : null;
  const prose = segs ? segs.flatMap((x) => (x.kind === "text" ? [x.text] : [])).join("\n\n") : body;
  const stickerRefs = segs ? segs.flatMap((x) => (x.kind === "sticker" ? [{ pack: x.pack, id: x.id }] : [])) : [];
  const images = imagesOf(msg.content);
  const docs = documentsOf(msg.content);

  const submitEdit = async () => {
    const trimmed = draft.trim();
    if (!trimmed || !onEdit || saving) return;
    setSaving(true);
    try {
      await onEdit(msg.seq, trimmed);
      setEditing(false);
    } finally {
      setSaving(false);
    }
  };

  return (
    <>
      {reports.map((r, i) => (
        <Turn key={i} mark={false}>
          <SkillReport {...r} />
        </Turn>
      ))}
      {(rest || skills.length > 0 || mentions.length > 0 || images.length > 0 || docs.length > 0) && (
        <div className="row-user" data-msg-seq={msg.seq}>
          {images.length > 0 && <MessageImages images={images} />}
          {docs.length > 0 && <MessageDocuments documents={docs} />}
          {editing ? (
            <div className="edit-card">
              <div className="edit-card-head">
                <span className="edit-card-title">{t("branch.editingHeader", { seq: msg.seq })}</span>
                <span className="edit-card-title-mobile">{t("branch.editingHeaderMobile")}</span>
                <span className="edit-card-seq mono">seq {msg.seq}</span>
              </div>
              <textarea
                autoFocus
                className="edit-input"
                aria-label={t("thread.editMessage")}
                rows={Math.min(10, Math.max(3, draft.split("\n").length))}
                value={draft}
                disabled={saving}
                onChange={(e) => setDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Escape") setEditing(false);
                  if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                    e.preventDefault();
                    void submitEdit();
                  }
                }}
              />
              <div className="edit-card-foot">
                <div className="edit-card-foot-left">
                  {branchPoint && onSwitchBranch ? (
                    <BranchSwitcher point={branchPoint} disabled={saving} onSwitch={onSwitchBranch} compact />
                  ) : (
                    <span className="muted edit-hint">{t("branch.editHint")}</span>
                  )}
                </div>
                <div className="edit-actions">
                  <button type="button" className="btn ghost sm edit-cancel-btn" disabled={saving} onClick={() => setEditing(false)}>
                    <kbd className="edit-kbd">Esc</kbd>
                    <span>{t("common.cancel")}</span>
                  </button>
                  <button type="button" className="btn primary sm edit-save-btn" disabled={saving || !draft.trim()} onClick={() => void submitEdit()}>
                    <span>{t("branch.saveResend")}</span>
                    <kbd className="edit-kbd on-primary">⌘↵</kbd>
                  </button>
                </div>
              </div>
            </div>
          ) : (
            (rest || skills.length > 0 || mentions.length > 0) && (
              <>
                {(prose || quotes.length > 0 || skills.length > 0 || mentions.length > 0) && (
                <div className={`bubble user ${highlighted ? "msg-flash" : ""}`}>
                  {(skills.length > 0 || mentions.length > 0) && (
                    <div className="skill-chips">
                      {skills.map((k, i) => (
                        <span key={`s-${i}`} className="skill-chip">
                          /{k}
                        </span>
                      ))}
                      {mentions.map((p, i) => (
                        <span key={`m-${i}`} className="mention-chip">
                          @{p}
                        </span>
                      ))}
                    </div>
                  )}
                  {quotes.map((q, i) => (
                    <QuoteCard key={i} text={q} />
                  ))}
                  {prose && (
                    <div className="plain" data-quote-content="">
                      {prose}
                    </div>
                  )}
                </div>
                )}
                {stickerRefs.map((r, i) => (
                  <StickerView key={`${r.pack}/${r.id}/${i}`} pack={r.pack} id={r.id} bounce className="sticker-user" />
                ))}
                {rest && (
                  <div className="msg-actions user-actions">
                    {branchPoint && onSwitchBranch && (
                      <BranchSwitcher point={branchPoint} disabled={!canEdit} onSwitch={onSwitchBranch} />
                    )}
                    {/* What was typed; a message that is only quotes gives those. */}
                    <MessageActions text={body || quotes.join("\n\n")} onQuote={onQuote} />
                    {canEdit && onEdit && (
                      <button
                        type="button"
                        className="msg-action-btn"
                        onClick={() => {
                          setDraft(rest);
                          setEditing(true);
                        }}
                      >
                        {t("thread.editMessage")}
                      </button>
                    )}
                  </div>
                )}
              </>
            )
          )}
        </div>
      )}
    </>
  );
});

// ----- assistant turn ------------------------------------------------------------------------

/** What turns share. It changes with the history and the session, never with a delta. */
interface TurnEnv {
  sessionId: string;
  workspaceRoot?: string | null;
  raw: RawMessage[];
  results: Map<string, ToolResult>;
  responses: ReturnType<typeof responsesById>;
  widgetsById: Map<string, ReturnType<typeof asWidget>>;
  supersededWidgets: Set<string>;
  canvasVersionByCall: Map<string, { docId: string; version: CanvasVersion }>;
  activeCanvasId?: string | null;
  onOpenCanvas?: (id: string, version?: number) => void;
  perTurn: TurnUsage[];
  pending: Set<string>;
  pendingInput: Set<string>;
  childByCall: Map<string, string>;
  halted: boolean;
  toolTimes: ToolTimes;
  folds: Folds;
  actions: WidgetActions;
  onTrace: (subSessionId: string) => void;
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
  onEditMessage?: (seq: number, text: string) => Promise<void>;
  onRegenerate?: (seq: number, opts?: { provider?: string; model?: string }) => Promise<void>;
  onSwitchBranch?: (targetSessionId: string, forkPointSeq: number) => Promise<void>;
  onQuote?: (text: string) => void;
  /** The ACP agent driving the session (#118): its permission requests get their own card. */
  acpAgent?: string | null;
}

/** What only the last turn has while it is in progress. */
interface LiveTail {
  mark: MarkState;
  working: boolean;
  approvals: PendingApproval[];
  running: Set<string>;
  outputs: Live["toolOutputs"];
  extra: ReactNode;
  liveTps: number | null;
}

const NO_RUNNING: Set<string> = new Set();
const NO_OUTPUTS: Live["toolOutputs"] = {};
const NO_SUBAGENTS: Record<string, SubagentLive> = {};

interface RowProps {
  group: Group;
  env: TurnEnv;
  busy: boolean;
  /** Compaction checkpoint cutting at this group, if any. */
  checkpoint?: Checkpoint;
  flash: boolean;
  /** Far from the end: the browser may skip it while it is off screen. */
  deferred: boolean;
  /** It was not there when the session was opened, so it fades in. */
  fresh: boolean;
  subagents: Record<string, SubagentLive>;
  tail?: LiveTail;
}

/** One user message or assistant turn. Memoized: streaming only renders the last one. */
const Row = memo(function Row({ group, env, busy, checkpoint, flash, deferred, fresh, subagents, tail }: RowProps) {
  const t = useT();
  // Decided once: swapping the element later would remount everything in it.
  const [entering] = useState(fresh);
  const className = deferred ? "group deferred" : "group";
  const content = (
    <>
      {/* The cut often falls inside a turn: it is marked above the turn that holds it. */}
      {checkpoint && (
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
      )}
      {group.kind === "user" ? (
        <UserBubble
          msg={group.msg}
          widgetsById={env.widgetsById}
          highlighted={flash}
          canEdit={!busy}
          branchPoint={env.branchPoints.get(group.msg.seq)}
          onSwitchBranch={env.onSwitchBranch}
          onEdit={env.onEditMessage}
          onQuote={env.onQuote}
        />
      ) : (
        <AssistantTurn msgs={group.msgs} env={env} busy={busy} highlighted={flash} subagents={subagents} tail={tail} />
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

function AssistantTurn({ msgs, env, busy, highlighted, subagents, tail }: { msgs: SourceMessage[]; env: TurnEnv; busy: boolean; highlighted?: boolean; subagents: Record<string, SubagentLive>; tail?: LiveTail }) {
  const { t, fmt } = useI18n();
  const { results, actions } = env;
  const running = tail?.running ?? NO_RUNNING;
  const working = !!tail?.working;
  const approvals = tail?.approvals ?? NO_APPROVALS;
  // `MotionConfig reducedMotion` only stops transforms; height needs asking for.
  const folding = foldingCard(BODY_GAP, !!useReducedMotion());
  const userTextsAfter = (seq: number) => env.raw.filter((m) => m.role === "user" && m.seq > seq).map(textOf);

  const renderBlock = (b: Exclude<TurnBlock, { type: "thinking" | "tool_group" }>) => {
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
      case "subagent": {
        const a = (b.call.arguments ?? {}) as { task?: string; profile?: string; agent?: string };
        return (
          <SubagentCard
            task={a.task ?? ""}
            profile={b.call.name === "spawn_acp_subagent" ? `acp:${a.agent ?? "?"}` : (a.profile ?? "explorer")}
            live={subagents[b.call.id]}
            result={results.get(b.call.id)}
            subSessionId={env.childByCall.get(b.call.id)}
            onTrace={env.onTrace}
          />
        );
      }
      case "file": {
        const file = parseDelivered(results.get(b.call.id)?.content ?? "");
        return file && <Attachments files={[file]} />;
      }
      case "ask_user":
        return <AskUserCard call={b.call} pending={env.pendingInput.has(b.call.id)} result={results.get(b.call.id)} onAnswer={(c) => env.onAnswer(b.call.id, c)} onSkip={() => actions.deny(b.call.id, "Skipped by user")} />;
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
  const list = segments(buildBlocks(msgs, succeeded));
  const turnCitations = useMemo(() => collectTurnCitations(msgs), [msgs]);
  const lastRaw = [...msgs].reverse().find((m) => !m.streaming);
  const seqs = new Set(msgs.map((m) => m.seq));
  // A turn with tools makes several model calls: the last one wrote the answer.
  const usage = [...env.perTurn].reverse().find((u) => seqs.has(u.seq));

  const firstSeq = msgs[0]?.seq;
  const turnBranchPoint = firstSeq != null ? env.branchPoints.get(firstSeq) : undefined;

  return (
    <Turn state={tail?.mark ?? "idle"} seq={firstSeq} highlighted={highlighted}>
      {list.map((seg, i) => {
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
              tools={{ sessionId: env.sessionId, results, running, times: env.toolTimes, liveOutputs: tail?.outputs ?? NO_OUTPUTS, onJumpToSeq: env.onJumpToSeq, onPrompt: env.actions.prompt, terminals: env.sessionTerminals, onOpenTerminal: env.onOpenTerminal }}
              folds={env.folds}
            />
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
  sessionTerminals?: TerminalInfo[];
  onOpenTerminal?: (termId: string) => void;
  /** Fetches the messages before those shown; `beforeApply` runs just before they appear. */
  onLoadOlder: (beforeApply: () => void) => Promise<void>;
  onTrace: (subSessionId: string) => void;
  onAnswer: (callId: string, content: string) => Promise<void>;
  onStartWithMcp: (serverId: string) => Promise<void>;
  onRetry: () => Promise<void>;
  onCancelAutoRetry: () => Promise<void>;
  providers?: Provider[];
  models?: string[];
  branchPoints?: Map<number, BranchPoint>;
  onEditMessage?: (seq: number, text: string) => Promise<void>;
  onRegenerate?: (seq: number, opts?: { provider?: string; model?: string }) => Promise<void>;
  onSwitchBranch?: (targetSessionId: string, forkPointSeq: number) => Promise<void>;
  onFork?: (upToSeq: number) => Promise<void>;
  /** Absent when the chat takes no more input. */
  onQuote?: (text: string) => void;
  onInspect: (turn: TurnUsage) => void;
  /** Told whether the reader has scrolled well away from the end. */
  onAway: (away: boolean) => void;
  handle?: Ref<ThreadHandle>;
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

export function Thread({ detail, live, pendingAction, toolTimes, actions, subagents, childSessions, canvases, activeCanvasId, onOpenCanvas, sessionTerminals, onOpenTerminal, onLoadOlder, onTrace, onAnswer, onStartWithMcp, onRetry, onCancelAutoRetry, providers = NO_PROVIDERS, models = NO_MODELS, branchPoints = NO_BRANCH_POINTS, onEditMessage, onRegenerate, onSwitchBranch, onFork, onQuote, onInspect, onAway, handle }: ThreadProps) {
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
    for (const msg of detail.raw) for (const p of msg.content) if (p.kind === "tool_result") m.set(p.tool_call_id, p);
    return m;
  }, [detail.raw]);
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
  const running = new Set(live.runningTools.map((c) => c.id));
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
  const edit = useStable(async (seq: number, text: string) => onEditMessage?.(seq, text));
  const regen = useStable(async (seq: number, opts?: { provider?: string; model?: string }) => onRegenerate?.(seq, opts));
  const switchBr = useStable(async (targetSessionId: string, forkPointSeq: number) => onSwitchBranch?.(targetSessionId, forkPointSeq));
  const quote = useStable((text: string) => onQuote?.(text));
  const openCanvas = useStable((id: string, version?: number) => onOpenCanvas?.(id, version));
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
  const env: TurnEnv = useMemo(
    () => ({
      sessionId: detail.id,
      workspaceRoot: detail.lineage.workspace_root,
      raw: detail.raw,
      results,
      responses,
      widgetsById,
      supersededWidgets,
      canvasVersionByCall,
      activeCanvasId,
      onOpenCanvas: openCanvas,
      perTurn,
      pending,
      pendingInput,
      childByCall,
      halted,
      toolTimes,
      folds,
      actions: widgetActions,
      onTrace: trace,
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
    [detail.id, detail.model, detail.provider, detail.provider_vendor, detail.settings.provider_id, detail.lineage.workspace_root, detail.raw, results, responses, widgetsById, supersededWidgets, canvasVersionByCall, activeCanvasId, openCanvas, perTurn, pending, pendingInput, childByCall, halted, toolTimes, folds, widgetActions, trace, answer, startWithMcp, jump, sessionTerminals, onOpenTerminal, inspect, providers, models, branchPoints, canFork, fork, canEdit, edit, canRegen, regen, canSwitch, switchBr, canQuote, quote, detail.acp?.agent_name],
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
    observer.observe(inner.current);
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
      }
    }
    if (pendingAction === "sending") return t("thread.waiting.sendingMessage");
    if (pendingAction === "approving") return t("thread.waiting.submittingApproval");
    return null;
  })();
  const hasTail = otherApprovals.length > 0 || skillRuns.length > 0 || busy || !!failure || !!waitingText;
  const shown: Group[] = hasTail && groups[groups.length - 1]?.kind !== "assistant" ? [...groups, { kind: "assistant", msgs: [] }] : groups;
  // Steps that belong to the turn in progress but have no place in its history yet.
  const extra = (
    <>
      {waitingText && (
        <div className="thread-waiting" role="status" aria-live="polite">
          <span className="thread-waiting-dot" aria-hidden="true" />
          <span>{waitingText}</span>
        </div>
      )}
      {skillRuns.map(([id, s]) => (
        <SubagentCard
          key={id}
          task={childSessions.find((c) => c.id === s.subSessionId)?.title ?? t("subagent.skillRunning")}
          profile={s.profile}
          live={s}
          subSessionId={s.subSessionId}
          onTrace={onTrace}
        />
      ))}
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
      if (seen.has(img.url)) return;
      seen.add(img.url);
      out.push(img);
    };
    for (const msg of detail.raw) {
      for (const img of imagesOf(msg.content)) {
        push({ url: attachmentUrl(img.attachment_id), filename: img.filename, width: img.width, height: img.height });
      }
      for (const p of msg.content) {
        if (p.kind !== "tool_result") continue;
        const file = parseDelivered(p.content);
        if (!file || file.display === "card") continue;
        if (resolveRenderer(file.mime_type, file.filename).preview !== "image") continue;
        push({ url: attachmentUrl(file.attachment_id), filename: file.filename, width: file.width, height: file.height });
      }
    }
    return out;
  }, [detail.raw]);

  return (
    <LightboxGalleryProvider images={galleryImages}>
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
        {shown.map((g, i) => {
          const isLast = i === shown.length - 1;
          const seqs = seqsOf(g);
          const spawns = g.kind === "assistant" && g.msgs.some((m) => m.content.some((p) => p.kind === "tool_call" && (p.name === "spawn_subagent" || p.name === "spawn_acp_subagent")));
          return (
            <Row
              key={groupKey(keys.current, g, total)}
              group={g}
              env={env}
              busy={busy}
              checkpoint={seqs.map((s) => cutMap.get(s)).find((c): c is Checkpoint => c !== undefined)}
              flash={flashSeq != null && seqs.includes(flashSeq)}
              deferred={shown.length >= DEFER_FROM && i < shown.length - NEAR_END}
              fresh={(seqs[0] ?? total) >= openedAt}
              subagents={spawns ? subagents : NO_SUBAGENTS}
              tail={
                isLast && g.kind === "assistant"
                  ? {
                      mark: markState,
                      working: busy,
                      approvals: otherApprovals,
                      running,
                      outputs: live.toolOutputs,
                      extra,
                      liveTps: liveStepTokensPerSec(live.steps.find((s) => !s.parts)),
                    }
                  : undefined
              }
            />
          );
        })}
        {live.compacting && (
          <div className="epoch compacting" role="status">
            {t("ctx.compacting")}
          </div>
        )}
        {live.compacted && !live.compacting && (
          <div className="epoch" role="status">
            {t("ctx.compactDone")}
          </div>
        )}
      </div>
    </div>
    </LightboxGalleryProvider>
  );
}
