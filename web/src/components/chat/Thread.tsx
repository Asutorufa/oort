import { Fragment, useCallback, useEffect, useImperativeHandle, useMemo, useRef, useState, type ReactNode, type Ref } from "react";
import type { Citation, RawMessage, SessionDetail, SessionSummary, ToolResult, TurnUsage } from "../../api/types";
import { ExternalLinkIcon, GlobeIcon, SearchIcon } from "../../brand/Icons";
import { OortMark, type MarkState } from "../../brand/OortMark";
import type { Live, SubagentLive, ToolTimes } from "../../hooks/useSessionStream";
import { asWidget, parseResponse, responsesById, type WidgetActions } from "../../widgets/protocol";
import { Widget, WidgetPlaceholder } from "../../widgets/WidgetRegistry";
import { JsonView } from "../common";
import { Markdown } from "./LazyMarkdown";
import { RowCard, SubagentCard } from "./SubagentCard";
import { LoopErrorCard } from "./LoopErrorCard";
import { documentsOf, imagesOf, MessageDocuments, MessageImages } from "./MessageImages";
import { AnimatePresence, motion } from "motion/react";
import { enter } from "../../lib/motion";
import { ApprovalCard, AskUserCard, McpConfiguredCard } from "./ToolCards";
import { useT } from "../../i18n";
import { ToolCard } from "./ToolCard";
import { QuoteCard } from "./Quotes";
import { MessageActions } from "./MessageActions";
import { splitQuotes } from "../../lib/quote";
import { buildBlocks, fromLive, fromRaw, segments, type ServerToolBlock, type SourceMessage, type TurnBlock } from "./blocks";
import { WorkSegment, type Folds } from "./WorkSegment";

const RENDER_WIDGET = "render_widget";

/** One user message, or one assistant turn (assistant + tool messages until the next user). */
type Group = { kind: "user"; msg: RawMessage } | { kind: "assistant"; msgs: SourceMessage[] };

function groupMessages(raw: RawMessage[], live: Live): Group[] {
  const out: Group[] = [];
  const assistant = () => {
    const last = out[out.length - 1];
    if (last?.kind === "assistant") return last;
    const next: Group = { kind: "assistant", msgs: [] };
    out.push(next);
    return next;
  };
  for (const m of raw) {
    if (m.role === "user") out.push({ kind: "user", msg: m });
    else assistant().msgs.push(fromRaw(m));
  }
  const tail = raw[raw.length - 1];
  const turnEnded = tail?.role === "assistant" && !tail.content.some((p) => p.kind === "tool_call");
  for (const step of live.steps) {
    // Already in the snapshot.
    if (step.seq < raw.length) continue;
    // A new user message is on its way: do not attach its reply to the previous turn.
    if (step.seq > raw.length && turnEnded && out[out.length - 1]?.kind === "assistant") out.push({ kind: "assistant", msgs: [] });
    assistant().msgs.push(fromLive(step));
  }
  return out;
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
function Turn({ mark = true, state = "idle", children }: { mark?: boolean; state?: MarkState; children: ReactNode }) {
  const t = useT();
  const working = state !== "idle";
  return (
    <div className={`row-assistant ${working ? "live" : ""}`}>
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

function UserBubble({
  msg,
  widgetsById,
  highlighted,
  canEdit,
  onEdit,
  onQuote,
}: {
  msg: RawMessage;
  widgetsById: Map<string, ReturnType<typeof asWidget>>;
  highlighted?: boolean;
  canEdit: boolean;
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
        <div className="row-user">
          {images.length > 0 && <MessageImages images={images} />}
          {docs.length > 0 && <MessageDocuments documents={docs} />}
          {editing ? (
            <div className="bubble user editing">
              <textarea
                autoFocus
                className="edit-input"
                rows={Math.min(10, Math.max(2, draft.split("\n").length))}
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
              <div className="edit-actions">
                <span className="muted edit-hint">{t("thread.editHint")}</span>
                <button type="button" className="btn ghost sm" disabled={saving} onClick={() => setEditing(false)}>
                  {t("common.cancel")}
                </button>
                <button type="button" className="btn primary sm" disabled={saving || !draft.trim()} onClick={() => void submitEdit()}>
                  {t("thread.editSave")}
                </button>
              </div>
            </div>
          ) : (
            (rest || skills.length > 0 || mentions.length > 0) && (
              <>
                <div className="bubble user">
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
                  {body && (
                    <div className="plain" data-quote-content="">
                      {body}
                    </div>
                  )}
                </div>
                {rest && (
                  <div className="msg-actions user-actions">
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
}

function serverToolHint(b: ServerToolBlock): string {
  const inp = (b.input && typeof b.input === "object" ? b.input : {}) as Record<string, unknown>;
  if (typeof inp.query === "string" && inp.query.trim()) return inp.query;
  if (Array.isArray(inp.queries) && inp.queries.length > 0) return String(inp.queries[0]);
  if (typeof inp.url === "string" && inp.url.trim()) return inp.url;
  if (b.action) return b.action;
  return "";
}

function ServerToolLine({ block }: { block: ServerToolBlock }) {
  const t = useT();
  const hint = serverToolHint(block);
  const state = block.result ? (block.result.is_error ? "error" : "ok") : "running";
  const summary = block.result?.summary;
  return (
    <ToolCard
      state={state}
      icon={block.name.includes("search") ? <SearchIcon size={13} /> : <GlobeIcon size={13} />}
      name={block.name}
      hint={hint}
      // "completed" only repeats the status pill.
      meta={summary && summary !== "completed" ? summary : undefined}
    >
      <div className="label">{t("thread.input")}</div>
      <JsonView value={block.input} />
      {block.result && (
        <>
          <div className="label">{block.result.is_error ? t("common.error") : t("thread.result")}</div>
          <pre className={block.result.is_error ? "error-text" : ""}>{block.result.summary}</pre>
        </>
      )}
    </ToolCard>
  );
}

function CitationBar({ citations }: { citations: Citation[] }) {
  const t = useT();
  if (!citations.length) return null;
  return (
    <div className="citation-bar" aria-label={t("thread.citations")}>
      <span className="citation-label">{t("thread.citations")}</span>
      <div className="citation-pills">
        {citations.map((c, i) => {
          const domain = c.domain || (() => {
            try {
              return new URL(c.url).hostname.replace(/^www\./, "");
            } catch {
              return c.url;
            }
          })();
          return (
            <a
              key={`${c.url}-${i}`}
              className="citation-pill"
              href={c.url}
              target="_blank"
              rel="noreferrer noopener"
              title={c.snippet || c.title || c.url}
            >
              <GlobeIcon size={11} />
              <span className="citation-domain">{domain}</span>
              {c.title && c.title !== domain && <span className="citation-title">{c.title}</span>}
              <ExternalLinkIcon size={10} />
            </a>
          );
        })}
      </div>
    </div>
  );
}

// ----- assistant turn ------------------------------------------------------------------------

interface ThreadProps {
  detail: SessionDetail;
  live: Live;
  toolTimes: ToolTimes;
  actions: WidgetActions;
  subagents: Record<string, SubagentLive>;
  childSessions: SessionSummary[];
  onTrace: (subSessionId: string) => void;
  onAnswer: (callId: string, content: string) => Promise<void>;
  onStartWithMcp: (serverId: string) => Promise<void>;
  onRetry: () => Promise<void>;
  onCancelAutoRetry: () => Promise<void>;
  onEditMessage?: (seq: number, text: string) => Promise<void>;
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
}

export function Thread({ detail, live, toolTimes, actions, subagents, childSessions, onTrace, onAnswer, onStartWithMcp, onRetry, onCancelAutoRetry, onEditMessage, onFork, onQuote, onInspect, onAway, handle }: ThreadProps) {
  const t = useT();
  const box = useRef<HTMLDivElement>(null);
  const inner = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const lastTop = useRef(0);
  const [open, setOpen] = useState<Record<string, boolean>>({});
  const folds: Folds = { open, set: (id, value) => setOpen((all) => ({ ...all, [id]: value })) };
  const groups = useMemo(() => groupMessages(detail.raw, live), [detail.raw, live]);
  const results = useMemo(() => {
    const m = new Map<string, ToolResult>();
    for (const msg of detail.raw) for (const p of msg.content) if (p.kind === "tool_result") m.set(p.tool_call_id, p);
    return m;
  }, [detail.raw]);
  const responses = useMemo(() => responsesById(detail.raw), [detail.raw]);
  const widgetsById = useMemo(() => {
    const m = new Map<string, ReturnType<typeof asWidget>>();
    for (const msg of detail.raw)
      for (const p of msg.content) if (p.kind === "tool_call" && p.name === RENDER_WIDGET) m.set(p.id, asWidget(p.arguments));
    return m;
  }, [detail.raw]);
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
  useImperativeHandle(handle, () => ({ toBottom: scrollBottom, toPending: scrollPending }), []);
  const measure = useCallback(() => {
    const el = box.current;
    if (el) onAway(el.scrollHeight - el.scrollTop - el.clientHeight > AWAY_PX);
  }, [onAway]);
  const widgetActions: WidgetActions = useMemo(
    () => ({
      ...actions,
      respond: async (callId, type, payload) => {
        scrollBottom();
        await actions.respond(callId, type, payload);
      },
      prompt: async (text) => {
        scrollBottom();
        await actions.prompt(text);
      },
      compact: async () => {
        scrollBottom();
        await actions.compact();
      },
    }),
    [actions],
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
  const userTextsAfter = (seq: number) => detail.raw.filter((m) => m.role === "user" && m.seq > seq).map(textOf);
  const pending = new Set(detail.pending_approvals.map((a) => a.call.id));
  const pendingInput = new Set(detail.pending_approvals.filter((a) => a.kind === "input").map((a) => a.call.id));
  const childByCall = new Map(childSessions.filter((c) => c.lineage.parent_tool_call_id).map((c) => [c.lineage.parent_tool_call_id!, c.id]));
  const running = new Set(live.runningTools.map((c) => c.id));
  const cutAt = new Set(detail.checkpoints.map((c) => c.up_to_seq));
  const failure = detail.last_error ?? null;
  const streaming = live.steps.some((step) => !step.parts);
  const busy = !failure && (detail.status === "running" || streaming || running.size > 0);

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

  const renderBlock = (b: Exclude<TurnBlock, { type: "thinking" | "tool_group" }>) => {
    switch (b.type) {
      case "text":
        return (
          <div className="text-block-wrap">
            {b.text.trim() && (
              <div data-quote-content="">
                <Markdown text={b.text} streaming={b.status === "streaming"} />
              </div>
            )}
            {b.citations.length > 0 && <CitationBar citations={b.citations} />}
          </div>
        );
      case "server_tool":
        return <ServerToolLine block={b} />;
      case "approval":
        return (
          <motion.div variants={enter} initial="hidden" animate="shown">
            <ApprovalCard pending={b.pending} onApprove={() => actions.approve(b.pending.call.id)} onDeny={(reason) => actions.deny(b.pending.call.id, reason)} />
          </motion.div>
        );
      case "subagent": {
        const a = (b.call.arguments ?? {}) as { task?: string; profile?: string };
        return (
          <SubagentCard
            task={a.task ?? ""}
            profile={a.profile ?? "explorer"}
            live={subagents[b.call.id]}
            result={results.get(b.call.id)}
            subSessionId={childByCall.get(b.call.id)}
            onTrace={onTrace}
          />
        );
      }
      case "ask_user":
        return <AskUserCard call={b.call} pending={pendingInput.has(b.call.id)} result={results.get(b.call.id)} onAnswer={(c) => onAnswer(b.call.id, c)} />;
      case "mcp_configured":
        return <McpConfiguredCard result={results.get(b.call.id)!} onStart={onStartWithMcp} />;
      case "widget": {
        const spec = asWidget(b.call.arguments);
        const res = results.get(b.call.id);
        const list = responses.get(b.call.id) ?? [];
        // Failed render_widget calls (validation errors) were never displayed; don't render broken cards.
        // Exception: `approval_diff` uses `is_error: true` to indicate the user declined the approval.
        if (res?.is_error && spec?.widget_type !== "approval_diff") return null;
        if (!spec && b.streaming) return <WidgetPlaceholder />;
        return spec ? (
          <Widget
            id={b.call.id}
            spec={spec}
            response={list[list.length - 1]}
            responses={list}
            pendingApproval={pending.has(b.call.id)}
            result={res}
            laterUserTexts={userTextsAfter(b.seq)}
            actions={widgetActions}
            disabled={detail.status === "halted" || b.streaming}
            streaming={b.streaming}
            onJumpToSeq={jumpToSeq}
          />
        ) : null;
      }
    }
  };

  const mcpShown = (id: string) => results.get(id)?.is_error === false;
  const turnBlocks = (msgs: SourceMessage[], approvals: TurnBlock[], working: boolean) => {
    const list = segments([...buildBlocks(msgs, mcpShown), ...approvals]);
    return list.map((seg, i) => {
      if (seg.kind === "block") return <Fragment key={seg.id}>{renderBlock(seg.block)}</Fragment>;
      const active =
        (working && i === list.length - 1) ||
        seg.items.some((b) => (b.type === "thinking" ? b.status === "streaming" : b.calls.some((c) => running.has(c.id))));
      return <WorkSegment key={seg.id} id={seg.id} items={seg.items} active={active} tools={{ sessionId: detail.id, results, running, times: toolTimes, liveOutputs: live.toolOutputs }} folds={folds} />;
    });
  };

  const otherApprovals = detail.pending_approvals.filter((a) => a.call.name !== RENDER_WIDGET && a.kind === "approval");
  // Subagents started by skills (`skill:` ids) have no tool call in this history: show them
  // while they run; their report arrives as a message.
  const reportsIn = new Set(detail.raw.filter((m) => m.role === "user").flatMap((m) => [...textOf(m).matchAll(/session="([^"]+)"/g)].map((x) => x[1])));
  const skillRuns = Object.entries(subagents).filter(([id, s]) => id.startsWith("skill:") && !reportsIn.has(s.subSessionId));

  const approvalBlocks: TurnBlock[] = otherApprovals.map((pa) => ({ type: "approval", id: `approval:${pa.call.id}`, pending: pa }));
  const markState: MarkState = !busy ? "idle" : running.size > 0 ? "running" : "thinking";
  const hasTail = approvalBlocks.length > 0 || skillRuns.length > 0 || busy || !!failure;
  const shown: Group[] = hasTail && groups[groups.length - 1]?.kind !== "assistant" ? [...groups, { kind: "assistant", msgs: [] }] : groups;
  // Steps that belong to the turn in progress but have no place in its history yet.
  const tail = (
    <>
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

  return (
    <div
      className="thread"
      ref={box}
      onScroll={(e) => {
        const el = e.currentTarget;
        // Only a move upwards is the reader's; a growing page must not stop the following.
        if (el.scrollTop < lastTop.current - 1) stick.current = false;
        if (el.scrollHeight - el.scrollTop - el.clientHeight < 60) stick.current = true;
        lastTop.current = el.scrollTop;
        measure();
      }}
    >
      <div className="thread-inner" ref={inner}>
        <AnimatePresence initial={false}>
          {shown.map((g, i) => {
            const isLast = i === shown.length - 1;
            return (
              <motion.div key={i} className="group" data-quote-message="" variants={enter} initial="hidden" animate="shown">
                {/* The cut often falls inside a turn: it is marked above the turn that holds it. */}
                {(g.kind === "user" ? [g.msg] : g.msgs).some((m) => cutAt.has(m.seq)) && <div className="epoch">{t("thread.compacted")}</div>}
                {g.kind === "user" ? (
                  <UserBubble msg={g.msg} widgetsById={widgetsById} highlighted={flashSeq === g.msg.seq} canEdit={!busy} onEdit={onEditMessage} onQuote={onQuote} />
                ) : (
                  <Turn state={isLast ? markState : "idle"}>
                    {turnBlocks(g.msgs, isLast ? approvalBlocks : [], isLast && busy)}
                    {isLast && tail}
                    {/* The turn in progress gets its actions once it is done; earlier ones keep theirs. */}
                    {!(isLast && busy) && g.msgs.length > 0 && (() => {
                      const lastRaw = [...g.msgs].reverse().find((m) => !m.streaming);
                      if (!lastRaw) return null;
                      const seqs = new Set(g.msgs.map((m) => m.seq));
                      // A turn with tools makes several model calls: the last one wrote the answer.
                      const usage = [...detail.usage.per_turn].reverse().find((u) => seqs.has(u.seq));
                      return (
                        <div className="msg-actions assistant-actions">
                          <MessageActions text={turnMarkdown(g.msgs)} onQuote={onQuote} onInspect={usage && (() => onInspect(usage))} />
                          {!busy && onFork && (
                            <button type="button" className="msg-action-btn" onClick={() => void onFork(lastRaw.seq + 1)}>
                              {t("thread.forkHere")}
                            </button>
                          )}
                        </div>
                      );
                    })()}
                  </Turn>
                )}
              </motion.div>
            );
          })}
        </AnimatePresence>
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
  );
}
