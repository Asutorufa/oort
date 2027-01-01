import { AnimatePresence } from "motion/react";
import { memo, useCallback, useRef, useState, type ClipboardEvent, type ReactNode } from "react";
import { hasMarker, segments as stickerSegments } from "../stickers/markers";
import { asWidget, parseResponse } from "../../widgets/protocol";
import { attachmentUrl, attachments as attachmentsApi, errorText } from "../../api";
import type { BranchPoint, RawMessage, SessionBot } from "../../api/types";
import type { Live } from "../../hooks/useSessionStream";
import { PaperclipIcon, Spinner, XIcon } from "../../brand/Icons";
import { OortMark, type MarkState } from "../../brand/OortMark";
import { BotAvatar } from "../everyday/BotAvatar";
import { BotFigure, hasPack } from "../everyday/BotFigure";
import { clipFor, type Mood } from "../../lib/botStage";
import { botName } from "../../lib/bots";
import { useT } from "../../i18n";
import { splitHostBlocks } from "../../lib/hostBlocks";
import { splitQuotes } from "../../lib/quote";
import { StickerView } from "../stickers/Sticker";
import { BranchSwitcher } from "./BranchControls";
import { MessageActions } from "./MessageActions";
import { MessageDocuments, MessageImages, documentsOf, imagesOf } from "./MessageImages";
import { QuoteCard } from "./Quotes";
import { Markdown } from "./LazyMarkdown";
import { PayloadCard } from "./automation/cards";
import { parseTriggerPayload } from "../../lib/triggerPayload";
import { HandoffCard } from "./handoff/HandoffCard";
import { RowCard } from "./SubagentCard";
import { fromLive, fromRaw, type SourceMessage } from "./blocks";
import { parseReferencedSessions, SessionMentionChip, SessionMentionPreviewModal, type ReferencedSessionMention } from "./SessionMentionPreview";
import { parseAttachedContexts } from "./attachedContext";
import { isImageFile, MAX_IMAGES } from "./imageQueue";
import { isPrivateSession } from "../../lib/privateChat";
import { pastedFiles, sizeLimit } from "./uploads";
import { formatBytes } from "../../lib/toolSummary";

export type Group = { kind: "user"; msg: RawMessage } | { kind: "assistant"; msgs: SourceMessage[] };

export function groupHistory(raw: RawMessage[]): Group[] {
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
export function withLive(history: Group[], raw: RawMessage[], total: number, steps: Live["steps"]): Group[] {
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

export const seqsOf = (g: Group) => (g.kind === "user" ? [g.msg.seq] : g.msgs.map((m) => m.seq));

/**
 * Keys that survive an older page: it can add messages to the front of the first turn, so a
 * group keeps the key any of its messages already had. `next` is the seq an empty turn will get.
 */
export function groupKey(known: Map<number, string>, g: Group, next: number): string {
  if (g.kind === "user") return `u${g.msg.seq}`;
  const seqs = seqsOf(g);
  const key = seqs.map((s) => known.get(s)).find((k) => k !== undefined) ?? `a${seqs[0] ?? next}`;
  for (const s of seqs) known.set(s, key);
  return key;
}

/** A function whose identity never changes but that always calls the latest version. */
export function useStable<A extends unknown[], R>(fn: (...args: A) => R): (...args: A) => R {
  const ref = useRef(fn);
  ref.current = fn;
  return useCallback((...args: A) => ref.current(...args), []);
}

export const textOf = (m: RawMessage) => m.content.map((p) => (p.kind === "text" ? p.text : "")).join("");

/** The Markdown of a turn's answer: its text blocks only, no thinking, tool calls or widgets. */
export const turnMarkdown = (msgs: SourceMessage[]) =>
  msgs
    .filter((m) => m.role === "assistant" && !m.streaming)
    .flatMap((m) => m.content.flatMap((p) => (p.kind === "text" && p.text.trim() ? [p.text.trim()] : [])))
    .join("\n\n");

// ----- user bubbles --------------------------------------------------------------------------

const SKILL_BLOCK = /<(?:active_skill|skill) name="([^"]+)">[\s\S]*?<\/(?:active_skill|skill)>\s*|<skill_already_loaded name="([^"]+)" \/>\s*/g;
const REPORT_BLOCK = /<subagent_result skill="([^"]+)"([^>]*)>\n?([\s\S]*?)\n?<\/subagent_result>\s*/g;
const MENTION_BLOCK = /<referenced_file path="([^"]+)">[\s\S]*?<\/referenced_file>\s*/g;
/** `@doc` mentions of project documents (#109); shown as `doc:<filename>` chips. */
const DOC_MENTION_BLOCK = /<referenced_project_doc\s+id="[^"]*"\s+filename="([^"]*)"[^>]*>[\s\S]*?<\/referenced_project_doc>\s*/g;
/** `@library` mentions of Library items (#318); shown as clickable `library:<title>` chips. */
const LIBRARY_MENTION_BLOCK = /<referenced_library_item\s+id="([^"]*)"\s+title="([^"]*)"[^>]*>[\s\S]*?<\/referenced_library_item>\s*/g;

const unescapeXmlAttr = (s: string) =>
  s.replace(/&quot;/g, '"').replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&");

/** Index of the last group that answers the latest trigger event; -1 without one. */
export function lastEventAnswer(groups: Group[]): number {
  let at = -1;
  groups.forEach((g, i) => {
    if (g.kind === "user" && parseTriggerPayload(textOf(g.msg))) at = i;
  });
  if (at < 0) return -1;
  const next = groups.findIndex((g, i) => i > at && g.kind === "user");
  return next < 0 ? groups.length - 1 : next - 1;
}

/** Splits a user message into a handoff (#200), attached skills, referenced files, referenced sessions, delegated-skill reports and the typed text. */
function parseUserText(text: string) {
  const skills: string[] = [];
  const mentions: string[] = [];
  const libraryMentions: Array<{ id: string; title: string }> = [];
  const reports: { skill: string; error: boolean; body: string }[] = [];
  const host = splitHostBlocks(text);
  let rest = host.rest.replace(REPORT_BLOCK, (_m, skill: string, attrs: string, body: string) => {
    reports.push({ skill, error: attrs.includes('error="true"'), body });
    return "";
  });
  const parsedSessions = parseReferencedSessions(rest);
  rest = parsedSessions.rest;
  // Plugin context snapshots (#252) show as `@<provider>:<ref>` chips.
  const attached = parseAttachedContexts(rest);
  rest = attached.rest;
  mentions.push(...attached.contexts.map((c) => c.mention));
  rest = rest.replace(MENTION_BLOCK, (_m, path: string) => {
    mentions.push(path);
    return "";
  });
  rest = rest.replace(DOC_MENTION_BLOCK, (_m, filename: string) => {
    mentions.push(`doc:${unescapeXmlAttr(filename)}`);
    return "";
  });
  rest = rest.replace(LIBRARY_MENTION_BLOCK, (_m, id: string, title: string) => {
    libraryMentions.push({ id: unescapeXmlAttr(id), title: unescapeXmlAttr(title) });
    return "";
  });
  rest = rest.replace(SKILL_BLOCK, (_m, a?: string, b?: string) => {
    skills.push((a ?? b)!);
    return "";
  });
  return { handoff: host.handoff, skills, mentions, libraryMentions, sessionMentions: parsedSessions.sessions, reports, rest: rest.trim() };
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
export function Turn({ mark = true, state = "idle", seq, highlighted, bot, mood, children }: { mark?: boolean; state?: MarkState; seq?: number; highlighted?: boolean; bot?: SessionBot; mood?: Mood; children: ReactNode }) {
  const t = useT();
  const working = state !== "idle";
  // A Named Bot (#256) answers with its own face in the gutter and its name over the reply.
  const face = mark && bot;
  // The latest turn of a bot with an animated pack (#328) overhangs into the left margin from the
  // 24 px avatar gutter so the text column keeps its exact width when the next turn takes over.
  const stage = mood && face && hasPack(bot) ? bot : undefined;
  return (
    <div className={`row-assistant ${working ? "live" : ""} ${highlighted ? "msg-flash" : ""} ${face ? "has-bot" : ""} ${stage ? "has-stage" : ""}`} data-msg-seq={seq}>
      <div className={`avatar ${stage ? "bot-stage-slot" : face ? "bot-face" : ""}`} role={working ? "status" : undefined} aria-label={working ? t("thread.waiting") : undefined}>
        {stage && mood ? <BotFigure bot={stage} clip={clipFor(mood)} size={64} /> : face ? <BotAvatar bot={bot} size={24} /> : mark && <OortMark size={18} state={state} />}
      </div>
      <div className="assistant-body">
        {stage && mood ? (
          <div className="msg-stage-head">
            <span className="msg-bot-name">{botName(stage)}</span>
            {mood !== "idle" && mood !== "done" && <span className={`msg-stage-mood ${mood}`}>{t(`bots.stage.${mood}`)}</span>}
          </div>
        ) : (
          face && <span className="msg-bot-name">{botName(bot)}</span>
        )}
        {children}
      </div>
    </div>
  );
}

export function firstRowSummary(row: Record<string, unknown> | undefined, spec?: { data?: Record<string, unknown> }): string {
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

interface EditAttachment {
  id: string;
  kind: "image" | "document";
  filename?: string;
  mediaType: string;
  sizeBytes?: number;
}

export const UserBubble = memo(function UserBubble({
  msg,
  widgetsById,
  highlighted,
  canEdit,
  branchPoint,
  onSwitchBranch,
  onEdit,
  onQuote,
  onOpenLibraryItem,
  sessionId,
}: {
  msg: RawMessage;
  /** Files added while editing go where the chat's own files are (#278). */
  sessionId: string;
  widgetsById: Map<string, ReturnType<typeof asWidget>>;
  highlighted?: boolean;
  canEdit: boolean;
  branchPoint?: BranchPoint;
  onSwitchBranch?: (targetSessionId: string, forkPointSeq: number) => Promise<void>;
  onEdit?: (seq: number, newText: string, attachmentIds?: string[]) => Promise<void>;
  onQuote?: (text: string) => void;
  onOpenLibraryItem?: (id: string) => void;
}) {
  const t = useT();
  const [editing, setEditing] = useState(false);
  // Filled from the message when editing starts.
  const [draft, setDraft] = useState("");
  const [draftAttachments, setDraftAttachments] = useState<EditAttachment[]>([]);
  const [uploading, setUploading] = useState(false);
  const [uploadErr, setUploadErr] = useState<string | null>(null);
  const filePickerRef = useRef<HTMLInputElement>(null);
  const [saving, setSaving] = useState(false);
  const [previewSession, setPreviewSession] = useState<ReferencedSessionMention | null>(null);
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
  const payload = parseTriggerPayload(text);
  if (payload) return <PayloadCard payload={payload} seq={msg.seq} highlighted={highlighted} />;
  const { handoff, skills, mentions, libraryMentions, sessionMentions, reports, rest } = parseUserText(text);
  // Leading blockquotes are the excerpts the message replies to.
  const { quotes, body } = splitQuotes(rest);
  // Sticker lines (#45) leave the bubble and show below it.
  const segs = hasMarker(body) ? stickerSegments(body) : null;
  const prose = segs ? segs.flatMap((x) => (x.kind === "text" ? [x.text] : [])).join("\n\n") : body;
  const stickerRefs = segs ? segs.flatMap((x) => (x.kind === "sticker" ? [{ pack: x.pack, id: x.id }] : [])) : [];
  const images = imagesOf(msg.content);
  const docs = documentsOf(msg.content);

  const uploadFiles = async (files: FileList | File[]) => {
    const list = Array.from(files);
    if (list.length === 0) return;
    if (draftAttachments.length + list.length > MAX_IMAGES) return setUploadErr(t("composer.imageLimit", { max: MAX_IMAGES }));
    const big = list.find((f) => f.size > sizeLimit(f));
    if (big) return setUploadErr(t("composer.fileTooLarge", { name: big.name, max: sizeLimit(big) / 1024 / 1024 }));
    setUploading(true);
    setUploadErr(null);
    try {
      const added: EditAttachment[] = [];
      for (const file of list) {
        const up = await attachmentsApi.upload(file, isPrivateSession(sessionId));
        added.push({
          id: up.id,
          kind: isImageFile({ type: up.mime_type }) ? "image" : "document",
          filename: up.filename ?? file.name,
          mediaType: up.mime_type,
          sizeBytes: up.size_bytes,
        });
      }
      setDraftAttachments((prev) => [...prev, ...added]);
    } catch (e) {
      setUploadErr(errorText(e));
    } finally {
      setUploading(false);
    }
  };

  const handleEditPaste = (e: ClipboardEvent<HTMLTextAreaElement>) => {
    const { files, keepText } = pastedFiles(e.clipboardData);
    if (!files.length) return;
    if (!keepText) e.preventDefault();
    void uploadFiles(files);
  };

  const canSubmitEdit = (draft.trim().length > 0 || draftAttachments.length > 0) && !saving && !uploading;

  const submitEdit = async () => {
    const trimmed = draft.trim();
    if ((!trimmed && draftAttachments.length === 0) || !onEdit || saving || uploading) return;
    setSaving(true);
    try {
      await onEdit(
        msg.seq,
        trimmed,
        draftAttachments.map((a) => a.id),
      );
      setEditing(false);
    } finally {
      setSaving(false);
    }
  };

  const startEditing = () => {
    setDraft(rest);
    setDraftAttachments([
      ...images.map((img): EditAttachment => ({
        id: img.attachment_id,
        kind: "image",
        filename: img.filename,
        mediaType: img.media_type,
      })),
      ...docs.map((doc): EditAttachment => ({
        id: doc.attachment_id,
        kind: "document",
        filename: doc.filename,
        mediaType: doc.media_type,
        sizeBytes: doc.size_bytes,
      })),
    ]);
    setUploadErr(null);
    setEditing(true);
  };

  return (
    <>
      {handoff && <HandoffCard block={handoff} />}
      {reports.map((r, i) => (
        <Turn key={i} mark={false}>
          <SkillReport {...r} />
        </Turn>
      ))}
      {(rest || skills.length > 0 || mentions.length > 0 || sessionMentions.length > 0 || images.length > 0 || docs.length > 0) && (
        <div className="row-user" data-msg-seq={msg.seq}>
          {!editing && images.length > 0 && <MessageImages images={images} />}
          {!editing && docs.length > 0 && <MessageDocuments documents={docs} />}
          {editing ? (
            <div className="edit-card">
              <div className="edit-card-head">
                <span className="edit-card-title">{t("branch.editingHeader", { seq: msg.seq })}</span>
                <span className="edit-card-title-mobile">{t("branch.editingHeaderMobile")}</span>
                <span className="edit-card-seq mono">seq {msg.seq}</span>
              </div>
              {draftAttachments.length > 0 && (
                <div className="edit-attachments">
                  {draftAttachments.map((att, idx) =>
                    att.kind === "image" ? (
                      <div key={`${att.id}-${idx}`} className="edit-att-img">
                        <img src={attachmentUrl(att.id)} alt={att.filename ?? t("image.alt")} />
                        <button
                          type="button"
                          className="edit-att-remove"
                          disabled={saving}
                          aria-label={t("common.delete")}
                          title={t("common.delete")}
                          onClick={() => setDraftAttachments((prev) => prev.filter((_, i) => i !== idx))}
                        >
                          <XIcon size={11} />
                        </button>
                      </div>
                    ) : (
                      <div key={`${att.id}-${idx}`} className="edit-att-doc">
                        <span className="edit-att-doc-name">{att.filename ?? att.id}</span>
                        {att.sizeBytes != null && <span className="dock-file-size">{formatBytes(att.sizeBytes)}</span>}
                        <button
                          type="button"
                          className="edit-att-doc-remove"
                          disabled={saving}
                          aria-label={t("common.delete")}
                          title={t("common.delete")}
                          onClick={() => setDraftAttachments((prev) => prev.filter((_, i) => i !== idx))}
                        >
                          <XIcon size={11} />
                        </button>
                      </div>
                    ),
                  )}
                </div>
              )}
              {uploadErr && <div className="edit-att-error">{uploadErr}</div>}
              <textarea
                autoFocus
                className="edit-input"
                aria-label={t("thread.editMessage")}
                rows={Math.min(10, Math.max(3, draft.split("\n").length))}
                value={draft}
                disabled={saving}
                onChange={(e) => setDraft(e.target.value)}
                onPaste={handleEditPaste}
                onKeyDown={(e) => {
                  if (e.key === "Escape") setEditing(false);
                  if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                    e.preventDefault();
                    void submitEdit();
                  }
                }}
              />
              <input
                ref={filePickerRef}
                type="file"
                multiple
                hidden
                onChange={(e) => {
                  if (e.target.files) void uploadFiles(e.target.files);
                  e.target.value = "";
                }}
              />
              <div className="edit-card-foot">
                <div className="edit-card-foot-left">
                  <button
                    type="button"
                    className="btn ghost sm edit-att-add"
                    disabled={saving || uploading}
                    aria-label={t("composer.attachFile")}
                    title={t("composer.attachFile")}
                    onClick={() => filePickerRef.current?.click()}
                  >
                    {uploading ? <Spinner size={13} /> : <PaperclipIcon size={14} />}
                  </button>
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
                  <button type="button" className="btn primary sm edit-save-btn" disabled={!canSubmitEdit} onClick={() => void submitEdit()}>
                    <span>{t("branch.saveResend")}</span>
                    <kbd className="edit-kbd on-primary">⌘↵</kbd>
                  </button>
                </div>
              </div>
            </div>
          ) : (
            (rest || skills.length > 0 || mentions.length > 0 || libraryMentions.length > 0 || sessionMentions.length > 0 || images.length > 0 || docs.length > 0) && (
              <>
                {(prose || quotes.length > 0 || skills.length > 0 || mentions.length > 0 || libraryMentions.length > 0 || sessionMentions.length > 0) && (
                <div className={`bubble user ${highlighted ? "msg-flash" : ""}`}>
                  {(skills.length > 0 || mentions.length > 0 || libraryMentions.length > 0 || sessionMentions.length > 0) && (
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
                      {libraryMentions.map((lm, i) =>
                        onOpenLibraryItem && lm.id ? (
                          <button
                            key={`lm-${lm.id}-${i}`}
                            type="button"
                            className="mention-chip is-clickable"
                            title={t("lib.openInLibrary")}
                            onClick={() => onOpenLibraryItem(lm.id)}
                          >
                            @library:{lm.title}
                          </button>
                        ) : (
                          <span key={`lm-${lm.id}-${i}`} className="mention-chip">
                            @library:{lm.title}
                          </span>
                        ),
                      )}
                      {sessionMentions.map((sm, i) => (
                        <SessionMentionChip key={`sm-${sm.id}-${i}`} mention={sm} onClick={() => setPreviewSession(sm)} />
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
                {(rest || images.length > 0 || docs.length > 0) && (
                  <div className="msg-actions user-actions">
                    {branchPoint && onSwitchBranch && (
                      <BranchSwitcher point={branchPoint} disabled={!canEdit} onSwitch={onSwitchBranch} />
                    )}
                    {/* What was typed; a message that is only quotes gives those. */}
                    {rest && <MessageActions text={body || quotes.join("\n\n")} onQuote={onQuote} />}
                    {canEdit && onEdit && (
                      <button
                        type="button"
                        className="msg-action-btn"
                        onClick={startEditing}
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
      <AnimatePresence>
        {previewSession && <SessionMentionPreviewModal key="preview" mention={previewSession} onClose={() => setPreviewSession(null)} />}
      </AnimatePresence>
    </>
  );
});

