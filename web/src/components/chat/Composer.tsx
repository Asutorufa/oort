import { ProviderIcon } from "../../brand/ProviderIcon";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { AnimatePresence, motion } from "motion/react";
import { ArrowUpIcon, BrainIcon, CheckIcon, GlobeIcon, ImagePlusIcon, MicIcon, ShieldIcon, Spinner, StickerIcon, StopIcon, XIcon } from "../../brand/Icons";
import type { Sticker } from "../../api/stickers";
import { StickerPicker } from "../stickers/StickerPicker";
import { withStickers } from "../stickers/markers";
import { commands as commandsApi, errorText, sessions as sessionsApi } from "../../api";
import { APPROVAL_POLICIES, REASONING_LEVELS, type ApprovalPolicy, type CommandInfo, type InvokedSkill, type ProjectRoot, type ReasoningEffort, type SessionMentionCandidate, type WorkspaceFileEntry } from "../../api/types";
import { AttachedMentionPills, MentionMenu, parseSessionMentionPath, type MentionCategoryTab } from "./MentionPicker";
import { isSessionOnlyMentionQuery } from "./sessionMention";
import { popover, snappy, tap } from "../../lib/motion";
import { NO_AUTOFILL_PROPS } from "../../lib/noAutofill";
import { useToast } from "../common/Toast";
import { Select } from "../ui";
import { DropZone, ImageStrip } from "./ComposerImages";
import { recordStickers, StickerStrip, usePendingStickers } from "./ComposerStickers";
import { QuoteBar } from "./Quotes";
import { withQuotes, type Quote } from "../../lib/quote";
import { settleDraft, updateDraft, useDraft } from "../../lib/drafts";
import { FILE_ACCEPT, MAX_IMAGES, useImageQueue } from "./imageQueue";
import { useT, type Key, type T } from "../../i18n";
import { useVoiceInput } from "../../hooks/useVoiceInput";
import { formatElapsed, insertTranscriptAtCursor } from "../../lib/voicePrefs";

/** Japanese descriptions for the builtin commands (the server's text is English). */
const COMMAND_TEXT: Record<string, Key> = {
  compact: "cmd.desc.compact",
  approval: "cmd.desc.approval",
  stop: "cmd.desc.stop",
  export: "cmd.desc.export",
  new: "cmd.desc.new",
};
// An agent's command of the same name (an ACP agent's own `/compact`) keeps its own text.
const describe = (t: T, c: CommandInfo) => (c.kind === "command" && !c.agent && COMMAND_TEXT[c.name] ? t(COMMAND_TEXT[c.name]) : c.description);

/** Commands that run as soon as they are picked (no argument to type). */
const INSTANT = new Set(["compact", "stop", "export", "handoff"]);

const NO_QUOTES: Quote[] = [];

/**
 * Floating input dock.
 *
 * `/` opens a palette with three groups — skills, system commands, and MCP prompts. Picking a skill
 * attaches it as a removable chip (sent with the next message); picking an MCP prompt opens an
 * inline argument popover (if it accepts arguments) or expands it via `prompts/get`.
 */
export function Composer({
  draftKey,
  busy,
  disabled,
  compacting,
  commands,
  policy,
  onPolicy,
  reasoning,
  effectiveReasoning,
  onReasoning,
  model,
  vendor,
  models,
  onModel,
  modelsFailed,
  webSearch,
  webSearchSupported,
  onWebSearch,
  onSend,
  onInterrupt,
  onCommand,
  onStop,
  sessionId,
  projectId,
  workspaceRoot,
  projectRoots,
  placeholder,
  autoFocus,
  toolsSlot,
  onToggleMode,
  modelSlot,
  quotes = NO_QUOTES,
  onRemoveQuotes,
  focusSignal,
  above,
}: {
  /** Where the unsent text, chips and mentions are kept (see `lib/drafts`). */
  draftKey: string;
  busy: boolean;
  disabled?: boolean;
  /** A summary is being written: nothing is sent, the draft stays. */
  compacting?: boolean;
  commands: CommandInfo[];
  policy?: ApprovalPolicy;
  onPolicy?: (p: ApprovalPolicy) => void;
  /** The session's thinking level and what `default` currently resolves to. */
  reasoning?: ReasoningEffort;
  effectiveReasoning?: ReasoningEffort;
  onReasoning?: (r: ReasoningEffort) => void;
  model?: string;
  /** Provider brand shown beside the model. */
  vendor?: string;
  /** Models the user can switch to (same provider); without it the model is shown read-only. */
  models?: string[];
  onModel?: (m: string) => void;
  modelsFailed?: boolean;
  webSearch?: boolean;
  webSearchSupported?: boolean;
  onWebSearch?: (enabled: boolean) => void;
  sessionId?: string;
  projectId?: string | null;
  workspaceRoot?: string | null;
  projectRoots?: ProjectRoot[];
  onSend: (text: string, skills: InvokedSkill[], attachmentIds: string[], mentionedFiles?: string[]) => Promise<void>;
  onInterrupt?: (text: string, skills: InvokedSkill[], attachmentIds: string[], mentionedFiles?: string[]) => Promise<void>;
  onCommand?: (name: string, args: string) => Promise<void>;
  onStop?: () => void;
  placeholder?: string;
  autoFocus?: boolean;
  /** Extra controls after the attach button. */
  toolsSlot?: ReactNode;
  /** Shift+Tab: switches between Plan and Act mode (#201). */
  onToggleMode?: () => void;
  /** A model control for when there is no session model to show yet. */
  modelSlot?: ReactNode;
  /** Excerpts queued to be quoted in the next message. */
  quotes?: Quote[];
  onRemoveQuotes?: (ids: number[]) => void;
  /** Changing it moves the cursor to the textarea. */
  focusSignal?: number;
  /** Shown just above the input. */
  above?: ReactNode;
}) {
  const { text, chips, mentions } = useDraft(draftKey);
  const setText = (next: string | ((cur: string) => string)) => updateDraft(draftKey, (d) => ({ text: typeof next === "function" ? next(d.text) : next }));
  const setChips = (next: CommandInfo[]) => updateDraft(draftKey, () => ({ chips: next }));
  const setMentions = (next: string[]) => updateDraft(draftKey, () => ({ mentions: next }));
  const t = useT();
  const [mentionFiles, setMentionFiles] = useState<WorkspaceFileEntry[]>([]);
  const [sessionMeta, setSessionMeta] = useState<Record<string, SessionMentionCandidate>>({});
  const [mentionTab, setMentionTab] = useState<MentionCategoryTab>("all");
  const [mentionSel, setMentionSel] = useState(0);
  const [sel, setSel] = useState(0);
  const [dismissed, setDismissed] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const [activePrompt, setActivePrompt] = useState<{
    cmd: CommandInfo;
    values: Record<string, string>;
    busy: boolean;
    error: string | null;
  } | null>(null);
  const area = useRef<HTMLTextAreaElement>(null);
  const root = useRef<HTMLDivElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  const toast = useToast();
  const images = useImageQueue(
    useCallback((why) => toast(why === "limit" ? t("composer.imageLimit", { max: MAX_IMAGES }) : t("composer.fileUnsupported"), "error"), [toast, t]),
  );
  const { pendingStickers, add: addSticker, remove: removeStickers } = usePendingStickers();
  /** Nothing may be left behind: every attached image has finished uploading. */
  const imagesReady = images.items.every((i) => i.status === "done");

  const query = /^\/([a-zA-Z0-9_:-]*)$/.exec(text)?.[1];
  const groups = useMemo(() => {
    if (query === undefined || dismissed === text || activePrompt) return null;
    const q = query.toLowerCase();
    const match = (c: CommandInfo) =>
      (c.name.toLowerCase().includes(q) ||
        (c.prompt_name?.toLowerCase().includes(q) ?? false) ||
        (c.server?.toLowerCase().includes(q) ?? false)) &&
      !chips.some((x) => x.name === c.name);
    const rank = (c: CommandInfo) => (c.name.toLowerCase().startsWith(q) || (c.prompt_name?.toLowerCase().startsWith(q) ?? false) ? 0 : 1);
    const pick = (kind: CommandInfo["kind"], agent = false) =>
      commands.filter((c) => c.kind === kind && !!c.agent === agent && match(c)).sort((a, b) => rank(a) - rank(b));
    return { skills: pick("skill").slice(0, 8), agent: pick("command", true), system: pick("command"), mcpPrompts: pick("mcp_prompt").slice(0, 8) };
  }, [query, commands, chips, dismissed, text, activePrompt]);
  const flat = groups ? [...groups.skills, ...groups.agent, ...groups.system, ...groups.mcpPrompts] : [];

  const mentionMatch = /(?:^|\s)@([^\s@]*)$/.exec(text);
  const mentionQuery = mentionMatch && dismissed !== text && !activePrompt ? mentionMatch[1] : null;
  const sessionOnlyQuery = mentionQuery !== null && isSessionOnlyMentionQuery(mentionQuery);
  const effectiveMentionTab: MentionCategoryTab = !sessionId || sessionOnlyQuery ? "sessions" : mentionTab;
  useEffect(() => {
    if (mentionQuery === null) {
      setMentionFiles([]);
      setMentionTab("all");
      return;
    }
    let active = true;
    const attachedSessionIds = new Set(
      mentions.map((m) => parseSessionMentionPath(m)?.sessionId).filter((id): id is string => Boolean(id)),
    );
    const notAttached = (f: WorkspaceFileEntry) => {
      if (mentions.includes(f.path)) return false;
      const parsed = parseSessionMentionPath(f.path);
      return !(parsed && attachedSessionIds.has(parsed.sessionId));
    };
    const timer = window.setTimeout(() => {
      const fetchEntries =
        effectiveMentionTab === "sessions"
          ? sessionsApi
              .mentionCandidates(mentionQuery, { projectId, exclude: sessionId, limit: 12 })
              .then((cands): WorkspaceFileEntry[] =>
                cands.map((c) => ({
                  path: `session:${c.id}`,
                  size_bytes: 0,
                  kind: "session",
                  description: c.title,
                  session: c,
                })),
              )
          : sessionsApi.files(sessionId!, mentionQuery, 20);
      fetchEntries
        .then((res) => {
          if (active) {
            const metaPatch: Record<string, SessionMentionCandidate> = {};
            for (const entry of res) {
              if (entry.session) metaPatch[entry.session.id] = entry.session;
            }
            if (Object.keys(metaPatch).length > 0) {
              setSessionMeta((prev) => ({ ...prev, ...metaPatch }));
            }
            setMentionFiles(res.filter(notAttached));
            setMentionSel(0);
          }
        })
        .catch(() => {
          if (active) setMentionFiles([]);
        });
    }, 120);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [mentionQuery, effectiveMentionTab, sessionId, projectId, workspaceRoot, mentions]);

  const workspaceMentionItems = useMemo(() => {
    if (effectiveMentionTab === "sessions") return [];
    const files = mentionFiles.filter((f) => f.kind !== "mcp_resource" && f.kind !== "session" && f.kind !== "project_doc");
    return effectiveMentionTab === "all" ? files.slice(0, 6) : files;
  }, [mentionFiles, effectiveMentionTab]);
  const mcpMentionItems = useMemo(
    () => (effectiveMentionTab === "sessions" ? [] : mentionFiles.filter((f) => f.kind === "mcp_resource")),
    [mentionFiles, effectiveMentionTab],
  );
  const docMentionItems = useMemo(
    () => (effectiveMentionTab === "sessions" ? [] : mentionFiles.filter((f) => f.kind === "project_doc")),
    [mentionFiles, effectiveMentionTab],
  );
  const sessionMentionItems = useMemo(
    () => (effectiveMentionTab === "files" ? [] : mentionFiles.filter((f) => f.kind === "session")),
    [mentionFiles, effectiveMentionTab],
  );
  const orderedMentions = useMemo(
    () => [...workspaceMentionItems, ...docMentionItems, ...mcpMentionItems, ...sessionMentionItems],
    [workspaceMentionItems, docMentionItems, mcpMentionItems, sessionMentionItems],
  );
  // Keyboard selection keeps the chosen row in view inside the scrolling `/` and `@` menus.
  const slashShown = flat.length > 0;
  const mentionsShown = orderedMentions.length > 0;
  useEffect(() => {
    if (!slashShown) return;
    root.current?.querySelector(".slash-menu li.active:not(.mention-row)")?.scrollIntoView({ block: "nearest" });
  }, [sel, slashShown]);
  useEffect(() => {
    if (!mentionsShown) return;
    root.current?.querySelector(".mention-row.active")?.scrollIntoView({ block: "nearest" });
  }, [mentionSel, mentionsShown]);

  const chooseMention = (entry: WorkspaceFileEntry) => {
    if (entry.session) {
      setSessionMeta((prev) => ({ ...prev, [entry.session!.id]: entry.session! }));
    }
    if (!mentions.includes(entry.path)) setMentions([...mentions, entry.path]);
    setText((cur) => cur.replace(/(?:^|\s)@[^\s@]*$/, (m) => (m.startsWith(" ") ? " " : "")));
    setMentionFiles([]);
    setMentionSel(0);
    area.current?.focus();
  };

  useEffect(() => {
    if (focusSignal) area.current?.focus();
  }, [focusSignal]);

  // Follows the text however it changed: typed, sent, or restored from a draft.
  useLayoutEffect(() => {
    const el = area.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 220)}px`;
  }, [text]);

  // A restored draft is continued from its end.
  useLayoutEffect(() => {
    const el = area.current;
    el?.setSelectionRange(el.value.length, el.value.length);
  }, []);

  // Report the floating dock's height so the scrolling thread leaves enough room above it.
  useLayoutEffect(() => {
    const el = root.current, host = el?.parentElement;
    if (!el || !host) return;
    let last = -1;
    const sync = () => {
      const h = Math.ceil(el.getBoundingClientRect().height);
      if (h !== last) { last = h; host.style.setProperty("--dock-height", `${h}px`); }
    };
    sync();
    if (typeof ResizeObserver === "undefined") return () => host.style.removeProperty("--dock-height");
    const ro = new ResizeObserver(sync);
    ro.observe(el, { box: "border-box" });
    return () => { ro.disconnect(); host.style.removeProperty("--dock-height"); };
  }, []);

  const runCommand = async (name: string, args: string) => {
    if (!onCommand) return;
    // What was typed, which a picked command may be only the start of.
    const typed = text;
    setSending(true);
    try {
      await onCommand(name, args);
      settleDraft(draftKey, { text: typed });
    } catch {
      // The caller shows the error.
    } finally {
      setSending(false);
    }
  };

  const resolveMcpPrompt = async (cmd: CommandInfo, values: Record<string, string>, mode: "expand" | "send") => {
    const missing = (cmd.arguments ?? []).filter((a) => a.required && !values[a.name]?.trim());
    if (missing.length > 0) {
      setActivePrompt((cur) => (cur ? { ...cur, error: t("composer.promptRequiredError") } : cur));
      return;
    }
    setActivePrompt((cur) => (cur ? { ...cur, busy: true, error: null } : cur));
    try {
      const res = await commandsApi.run(cmd.name, sessionId, undefined, {
        prompt_arguments: values,
        mode: mode === "send" && sessionId ? "send" : "expand",
      });
      setActivePrompt(null);
      if (mode === "send" && !sessionId && res.effect.insert_text) {
        await onSend(res.effect.insert_text, [], [], []);
      } else if (res.effect.insert_text !== undefined) {
        setText(res.effect.insert_text);
      }
      area.current?.focus();
    } catch (e) {
      const msg = errorText(e);
      setActivePrompt((cur) => (cur ? { ...cur, busy: false, error: msg } : cur));
      toast(msg, "error");
    }
  };

  const choose = (c: CommandInfo) => {
    setSel(0);
    if (c.kind === "mcp_prompt") {
      setText("");
      if ((c.arguments ?? []).length > 0) {
        setActivePrompt({ cmd: c, values: {}, busy: false, error: null });
      } else {
        void resolveMcpPrompt(c, {}, "expand");
      }
      return;
    }
    if (c.kind === "skill") {
      setChips([...chips, c]);
      setText("");
    } else if (!c.agent && INSTANT.has(c.name) && !c.argument_hint) {
      runCommand(c.name, "");
    } else {
      setText(`/${c.name} `);
    }
    area.current?.focus();
  };

  const submit = async (how: "send" | "interrupt") => {
    const t = text.trim();
    // `/command args` typed in full runs the command.
    const typed = /^\/([a-z0-9-]+(?::[a-z0-9-]+)?)(?:\s+(.*))?$/s.exec(t);
    const cmd = typed && commands.find((c) => c.kind === "command" && c.name === typed[1]);
    if (cmd) return runCommand(cmd.name, typed[2]?.trim() ?? "");
    if ((!t && chips.length === 0 && images.items.length === 0 && pendingStickers.length === 0 && mentions.length === 0 && quotes.length === 0) || !imagesReady || sending || compacting) return;
    const skills: InvokedSkill[] = chips.map((c) => ({ name: c.name }));
    let body = t;
    // The server reads `/skill args` only at the very start, which quotes would take, and up to
    // the end, where stickers would become arguments.
    if ((quotes.length || pendingStickers.length) && typed && commands.some((c) => c.kind === "skill" && c.name === typed[1])) {
      skills.unshift({ name: typed[1], arguments: typed[2]?.trim() || undefined });
      body = "";
    }
    const quoted = quotes.map((q) => q.id);
    const stickers = pendingStickers;
    const message = withQuotes(quotes, withStickers(body, stickers));
    const sent = images.items.map((i) => i.key);
    const ids = images.items.map((i) => i.id!);
    setSending(true);
    try {
      const files = [...mentions];
      await (how === "interrupt" && onInterrupt ? onInterrupt(message, skills, ids, files) : onSend(message, skills, ids, files));
      images.remove(sent);
      removeStickers(stickers);
      recordStickers(stickers);
      // Through the store, which also works when the chat was left while sending.
      settleDraft(draftKey, { text, quoteIds: quoted, chips: chips.map((c) => c.name), mentions: files });
    } catch {
      // The caller shows the error; the text stays so nothing is lost.
    } finally {
      setSending(false);
      area.current?.focus();
    }
  };

  // A picked sticker (#45) waits for the next message; with Shift it goes out on its own at once
  // (a steer mid-turn) and the draft stays as it is.
  const [stickersOpen, setStickersOpen] = useState(false);
  const pickSticker = async (s: Sticker, sendNow: boolean) => {
    setStickersOpen(false);
    area.current?.focus();
    if (!sendNow) return addSticker(s);
    try {
      await onSend(withStickers("", [s]), [], [], []);
      recordStickers([s]);
    } catch {
      // The caller shows the error.
    }
  };

  const effective = REASONING_LEVELS.find((l) => l.value === effectiveReasoning);
  const canSend = (text.trim() !== "" || chips.length > 0 || images.items.length > 0 || pendingStickers.length > 0 || mentions.length > 0 || quotes.length > 0) && imagesReady && !sending && !disabled && !compacting;

  // Voice input (two-tier STT): draft-first with live interim preview & optional auto-send.
  const voiceBaseRef = useRef<{ draft: string; start: number; end: number } | null>(null);
  const pendingAutoSendRef = useRef(false);
  const holdTimerRef = useRef<number>(0);
  const heldRef = useRef(false);

  const captureDraftRange = () => {
    const el = area.current;
    const start = el?.selectionStart ?? text.length;
    const end = el?.selectionEnd ?? text.length;
    voiceBaseRef.current = { draft: text, start, end };
  };

  const voice = useVoiceInput({
    onInterim: (interim) => {
      const base = voiceBaseRef.current;
      if (!base) return;
      const merged = insertTranscriptAtCursor(base.draft, interim, base.start, base.end);
      setText(merged.text);
    },
    onCommit: (transcript, autoSend) => {
      const base = voiceBaseRef.current ?? { draft: text, start: text.length, end: text.length };
      voiceBaseRef.current = null;
      const merged = insertTranscriptAtCursor(base.draft, transcript, base.start, base.end);
      setText(merged.text);
      if (autoSend && merged.text.trim()) {
        pendingAutoSendRef.current = true;
      } else {
        requestAnimationFrame(() => {
          const el = area.current;
          if (!el) return;
          el.focus();
          el.setSelectionRange(merged.caret, merged.caret);
        });
      }
    },
    onCancel: () => {
      const base = voiceBaseRef.current;
      voiceBaseRef.current = null;
      if (base) setText(base.draft);
    },
    onError: (msg) => toast(msg, "error"),
  });

  const submitRef = useRef(submit);
  submitRef.current = submit;

  useEffect(() => {
    if (!pendingAutoSendRef.current) return;
    if (canSend) {
      pendingAutoSendRef.current = false;
      void submitRef.current("send");
    }
  }, [canSend, text]);

  // Allow Esc to cancel an active recording from anywhere inside the window.
  const { state: voiceState, cancel: cancelVoice } = voice;
  useEffect(() => {
    if (voiceState === "idle") return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        cancelVoice();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [voiceState, cancelVoice]);

  const onMicPointerDown = (e: React.PointerEvent<HTMLButtonElement>) => {
    if (disabled || compacting || voice.state !== "idle") return;
    if (e.pointerType !== "touch") return;
    heldRef.current = false;
    window.clearTimeout(holdTimerRef.current);
    holdTimerRef.current = window.setTimeout(() => {
      heldRef.current = true;
      captureDraftRange();
      voice.start();
    }, 350);
  };

  const onMicPointerUp = () => {
    window.clearTimeout(holdTimerRef.current);
    if (heldRef.current) {
      heldRef.current = false;
      voice.stop();
    }
  };

  const onMicClick = () => {
    if (disabled || compacting) return;
    if (voice.state === "idle") {
      captureDraftRange();
      voice.start();
    } else if (voice.state === "recording") {
      voice.stop();
    }
  };
  const option = (c: CommandInfo) => {
    const i = flat.indexOf(c);
    if (c.kind === "mcp_prompt") {
      return (
        <li
          key={`${c.kind}:${c.name}`}
          className={`slash-row-mcp ${i === sel ? "active" : ""}`}
          onMouseEnter={() => setSel(i)}
          onMouseDown={(e) => (e.preventDefault(), choose(c))}
        >
          <span className="slash-name">/{c.name}</span>
          <span className="slash-desc">
            {c.description}
            {c.argument_hint ? ` (${c.argument_hint})` : ""}
          </span>
          {c.server && <span className="mcp-badge-server">{c.server}</span>}
        </li>
      );
    }
    return (
      <li key={`${c.kind}:${c.name}`} className={i === sel ? "active" : ""} onMouseEnter={() => setSel(i)} onMouseDown={(e) => (e.preventDefault(), choose(c))}>
        <span className="slash-name">/{c.name}</span>
        <span className="slash-hint">{c.argument_hint ?? ""}</span>
        <span className="slash-desc">
          {describe(t, c)}
          {c.subagent && <span className="pill tiny">Subagent</span>}
        </span>
      </li>
    );
  };

  return (
    <div className="dock-wrap" ref={root}>
      <DropZone anchor={root} disabled={disabled} onFiles={images.add} />
      {above}
      <div className={`dock ${disabled ? "disabled" : ""}`}>
        <AnimatePresence>
        {groups && flat.length > 0 && (
          <motion.div className="slash-menu" role="listbox" variants={popover("bottom")} initial="hidden" animate="shown" exit="exit" style={{ transformOrigin: "bottom center" }}>
            {groups.skills.length > 0 && (
              <>
                <div className="slash-group">{t("composer.skills")}</div>
                <ul>{groups.skills.map(option)}</ul>
              </>
            )}
            {groups.agent.length > 0 && (
              <>
                <div className={`slash-group ${groups.skills.length > 0 ? "slash-group-sep" : ""}`}>{t("acp.commands")}</div>
                <ul>{groups.agent.map(option)}</ul>
              </>
            )}
            {groups.system.length > 0 && (
              <>
                <div className={`slash-group ${groups.skills.length > 0 || groups.agent.length > 0 ? "slash-group-sep" : ""}`}>{t("composer.commands")}</div>
                <ul>{groups.system.map(option)}</ul>
              </>
            )}
            {groups.mcpPrompts.length > 0 && (
              <>
                <div className={`slash-group ${(groups.skills.length > 0 || groups.agent.length > 0 || groups.system.length > 0) ? "slash-group-sep" : ""}`}>{t("composer.mcpPrompts")}</div>
                <ul>{groups.mcpPrompts.map(option)}</ul>
              </>
            )}
            <div className="slash-foot">
              <kbd>↑</kbd>
              <kbd>↓</kbd> {t("composer.navigate")} <kbd>Enter</kbd> {t("composer.choose")} <kbd>Esc</kbd> {t("composer.dismiss")}
            </div>
          </motion.div>
        )}
        {activePrompt && (
          <motion.div
            key="mcp-prompt-popover"
            className="mcp-prompt-popover"
            role="dialog"
            aria-label={t("composer.promptArgsTitle")}
            variants={popover("bottom")}
            initial="hidden"
            animate="shown"
            exit="exit"
            style={{ transformOrigin: "bottom center" }}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                setActivePrompt(null);
                area.current?.focus();
              }
            }}
          >
            <div className="mcp-prompt-popover-head">
              <div className="mcp-prompt-popover-title">
                <div className="mcp-prompt-popover-name-row">
                  <span className="mcp-prompt-popover-name">/{activePrompt.cmd.name}</span>
                  {activePrompt.cmd.server && <span className="mcp-badge-server accent">{activePrompt.cmd.server}</span>}
                </div>
                {activePrompt.cmd.description && <p className="mcp-prompt-popover-desc">{activePrompt.cmd.description}</p>}
              </div>
              <button
                type="button"
                className="mcp-prompt-popover-close"
                aria-label={t("common.close")}
                onClick={() => {
                  setActivePrompt(null);
                  area.current?.focus();
                }}
              >
                <XIcon size={14} stroke={2} />
              </button>
            </div>
            <div className="mcp-prompt-args-grid">
              {(activePrompt.cmd.arguments ?? []).map((arg, idx, arr) => (
                <div
                  key={arg.name}
                  className={`mcp-prompt-arg-field ${!arg.required && arr.length % 2 === 1 && idx === arr.length - 1 ? "full" : ""}`}
                >
                  <label htmlFor={`mcp-arg-${arg.name}`}>
                    {arg.name}{" "}
                    {arg.required ? (
                      <span className="mcp-prompt-arg-req">*</span>
                    ) : (
                      <span className="mcp-prompt-arg-opt">{t("composer.promptOptional")}</span>
                    )}
                  </label>
                  <input
                    id={`mcp-arg-${arg.name}`}
                    type="text"
                    autoFocus={idx === 0}
                    value={activePrompt.values[arg.name] ?? ""}
                    placeholder={arg.description ?? ""}
                    disabled={activePrompt.busy}
                    onChange={(e) =>
                      setActivePrompt((cur) =>
                        cur ? { ...cur, error: null, values: { ...cur.values, [arg.name]: e.target.value } } : cur,
                      )
                    }
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                        e.preventDefault();
                        void resolveMcpPrompt(activePrompt.cmd, activePrompt.values, "expand");
                      }
                    }}
                  />
                </div>
              ))}
            </div>
            {activePrompt.error && <div className="error-text">{activePrompt.error}</div>}
            <div className="mcp-prompt-popover-foot">
              <span className="mcp-prompt-popover-hint">{t("composer.promptResolvesVia")}</span>
              <div className="mcp-prompt-popover-actions">
                <button
                  type="button"
                  className="btn small"
                  disabled={activePrompt.busy}
                  onClick={() => void resolveMcpPrompt(activePrompt.cmd, activePrompt.values, "expand")}
                >
                  {activePrompt.busy ? t("composer.promptLoading") : t("composer.promptExpand")}
                </button>
                <button
                  type="button"
                  className="btn primary small"
                  disabled={activePrompt.busy}
                  onClick={() => void resolveMcpPrompt(activePrompt.cmd, activePrompt.values, "send")}
                >
                  {t("composer.promptSend")}
                </button>
              </div>
            </div>
          </motion.div>
        )}
        {mentionQuery !== null && (orderedMentions.length > 0 || (sessionId && mentionTab !== "all")) && (
          <MentionMenu
            workspaceItems={workspaceMentionItems}
            docItems={docMentionItems}
            mcpItems={mcpMentionItems}
            sessionItems={sessionMentionItems}
            ordered={orderedMentions}
            selectedIndex={mentionSel}
            projectRoots={projectRoots}
            currentProjectId={projectId}
            showTabs={Boolean(sessionId)}
            activeTab={effectiveMentionTab}
            onTabChange={(tab) => {
              setMentionTab(tab);
              setMentionSel(0);
            }}
            onSelectIndex={setMentionSel}
            onChoose={chooseMention}
          />
        )}
        </AnimatePresence>
        <QuoteBar quotes={quotes} onRemove={(id) => onRemoveQuotes?.([id])} />
        <ImageStrip items={images.items} onRemove={(key) => images.remove([key])} onRetry={images.retry} />
        <StickerStrip items={pendingStickers} onRemove={(s) => removeStickers([s])} />
        {(chips.length > 0 || mentions.length > 0) && (
          <div className="attached">
            <AttachedMentionPills
              mentions={mentions}
              sessionMeta={sessionMeta}
              onRemove={(path) => setMentions(mentions.filter((x) => x !== path))}
              onCycleSessionMode={(oldPath, nextPath) =>
                setMentions(mentions.map((x) => (x === oldPath ? nextPath : x)))
              }
            />
            {chips.map((c) => (
              <span key={c.name} className="attached-chip" title={c.description}>
                /{c.name}
                {c.subagent && <span className="pill tiny">Subagent</span>}
                <button aria-label={t("composer.removeChip", { name: c.name })} onClick={() => setChips(chips.filter((x) => x.name !== c.name))}>
                  <XIcon size={12} stroke={2} />
                </button>
              </span>
            ))}
            {chips[chips.length - 1]?.argument_hint && <span className="muted">{t("composer.argHint", { hint: chips[chips.length - 1].argument_hint ?? "" })}</span>}
          </div>
        )}
        <textarea
          ref={area}
          {...NO_AUTOFILL_PROPS}
          rows={1}
          autoFocus={autoFocus}
          value={text}
          disabled={disabled}
          placeholder={compacting ? t("ctx.compactingPlaceholder") : (placeholder ?? (busy ? t("composer.placeholderBusy") : t("composer.placeholder")))}
          onPaste={(e) => {
            const files = [...e.clipboardData.items].flatMap((i) => (i.kind === "file" && i.type.startsWith("image/") ? [i.getAsFile()] : [])).filter((f) => f !== null);
            if (!files.length) return;
            // Text in the same clipboard is still pasted as usual.
            if (!e.clipboardData.types.includes("text/plain")) e.preventDefault();
            images.add(files);
          }}
          onChange={(e) => {
            setText(e.target.value);
            setSel(0);
          }}
          onKeyDown={(e) => {
            if (flat.length) {
              if (e.key === "ArrowDown") return e.preventDefault(), setSel((sel + 1) % flat.length);
              if (e.key === "ArrowUp") return e.preventDefault(), setSel((sel - 1 + flat.length) % flat.length);
              if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing)) return e.preventDefault(), choose(flat[sel]);
              if (e.key === "Escape") return e.preventDefault(), setDismissed(text);
            }
            if (mentionQuery !== null && orderedMentions.length) {
              if (e.key === "ArrowDown") return e.preventDefault(), setMentionSel((mentionSel + 1) % orderedMentions.length);
              if (e.key === "ArrowUp") return e.preventDefault(), setMentionSel((mentionSel - 1 + orderedMentions.length) % orderedMentions.length);
              if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing)) return e.preventDefault(), chooseMention(orderedMentions[mentionSel]);
              if (e.key === "Escape") return e.preventDefault(), setDismissed(text);
            }
            if (e.key === "Tab" && e.shiftKey && onToggleMode && !e.nativeEvent.isComposing) return e.preventDefault(), onToggleMode();
            if (e.key === "Backspace" && text === "") {
              if (chips.length) setChips(chips.slice(0, -1));
              else if (quotes.length) onRemoveQuotes?.([quotes[quotes.length - 1].id]);
            }
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault();
              submit("send");
            }
          }}
        />
        {voice.state !== "idle" ? (
          <div className="dock-voice-bar" role="status" aria-live="polite">
            <div className="voice-status">
              {voice.state === "recording" ? (
                <>
                  <span className="voice-dot" aria-hidden="true" />
                  <div className="voice-bars" aria-hidden="true">
                    {voice.levels.map((lvl, i) => (
                      <span key={i} className="voice-bar" style={{ transform: `scaleY(${lvl.toFixed(2)})` }} />
                    ))}
                  </div>
                  <span className="voice-timer">{formatElapsed(voice.elapsedSec)}</span>
                </>
              ) : (
                <>
                  <Spinner size={14} />
                  <span className="voice-label">{t("voice.transcribing")}</span>
                </>
              )}
            </div>
            <div className="voice-actions">
              <button type="button" className="tool-btn" onClick={voice.cancel} aria-label={t("voice.cancel")} title={`${t("voice.cancel")} (Esc)`}>
                <XIcon size={14} />
                <span className="tool-label">{t("voice.cancel")}</span>
              </button>
              {voice.state === "recording" && (
                <button type="button" className="btn primary small voice-done-btn" onClick={voice.stop}>
                  <CheckIcon size={13} />
                  {t("voice.done")}
                </button>
              )}
            </div>
          </div>
        ) : (
        <div className="dock-bar-box">
        <div className="dock-bar">
          <div className="dock-tools">
            <button type="button" className="tool-btn" disabled={disabled} aria-label={t("composer.attachFile")} title={t("composer.attachFile")} onClick={() => picker.current?.click()}>
              <ImagePlusIcon size={14} />
            </button>
            <span className="sticker-anchor">
              <button
                type="button"
                className={`tool-btn sticker-toggle${stickersOpen ? " on" : ""}`}
                disabled={disabled || compacting}
                aria-label={t("stickers.button")}
                aria-expanded={stickersOpen}
                title={t("stickers.button")}
                onClick={() => setStickersOpen((o) => !o)}
              >
                <StickerIcon size={15} />
              </button>
              {stickersOpen && <StickerPicker onPick={(s, sendNow) => void pickSticker(s, sendNow)} onClose={() => setStickersOpen(false)} />}
            </span>
            {voice.supported && (
              <button
                type="button"
                className="tool-btn"
                disabled={disabled || compacting}
                aria-label={t("voice.mic")}
                title={t("voice.micHint")}
                onClick={onMicClick}
                onPointerDown={onMicPointerDown}
                onPointerUp={onMicPointerUp}
                onPointerCancel={onMicPointerUp}
              >
                <MicIcon size={14} />
              </button>
            )}
            <input
              ref={picker}
              type="file"
              hidden
              multiple
              accept={FILE_ACCEPT}
              onChange={(e) => {
                images.add([...(e.target.files ?? [])]);
                // Lets the same file be picked again.
                e.target.value = "";
              }}
            />
            <span className="dock-div" aria-hidden="true" />
            {toolsSlot}
            {webSearchSupported && onWebSearch && (
              <button
                type="button"
                className={`tool-btn search-toggle ${webSearch ? "on" : ""}`}
                aria-pressed={!!webSearch}
                aria-label={t("composer.webSearch")}
                title={webSearch ? t("composer.webSearchOn") : t("composer.webSearch")}
                onClick={() => onWebSearch(!webSearch)}
              >
                <GlobeIcon size={15} />
                <span className="tool-label">{t("composer.search")}</span>
                {webSearch && <span className="tool-dot" aria-hidden="true" />}
              </button>
            )}
            {reasoning && onReasoning && (
              <Select<ReasoningEffort>
                variant="tool"
                className={reasoning === "default" || reasoning === "off" ? "" : "on"}
                placement="top"
                ariaLabel={t("reasoning.label")}
                title={
                  reasoning === "default" && effective && effective.value !== "default"
                    ? `${t("reasoning.pillDefault", { level: t(effective.label) })} · ${t("reasoning.pillHint")}`
                    : t("reasoning.pillHint")
                }
                icon={<BrainIcon size={15} />}
                value={reasoning}
                onChange={onReasoning}
                renderValue={(o) => t("reasoning.pill", { level: o ? String(o.label) : "" })}
                options={REASONING_LEVELS.map((l) => ({ value: l.value, label: t(l.label), description: t(l.description) }))}
              />
            )}
            {policy && onPolicy && (
              <Select<ApprovalPolicy>
                variant="tool"
                placement="top"
                ariaLabel={t("policy.label")}
                title={t("policy.label")}
                icon={<ShieldIcon size={15} />}
                value={policy}
                onChange={onPolicy}
                renderValue={() => t(`policy.${policy}.short`)}
                options={APPROVAL_POLICIES.map((p) => ({ value: p.value, label: t(p.label), description: t(p.hint) }))}
              />
            )}
          </div>
          <div className="dock-end">
          {modelSlot}
          {model && onModel ? (
            <Select<string>
              variant="tool"
              placement="top"
              align="end"
              className="dock-model-pick"
              menuClassName="model-menu"
              ariaLabel={t("composer.model")}
              title={`${model} · ${t("composer.modelSwitch")}`}
              value={model}
              onChange={(m) => m !== model && onModel(m)}
              renderValue={() => model}
              options={[...new Set([model, ...(models ?? [])])].map((m) => ({
                value: m,
                label: <span className="mono">{m}</span>,
                icon: <ProviderIcon vendor={vendor} size={14} />,
                description: m === model ? (modelsFailed ? `${t("composer.modelCurrent")} · ${t("composer.modelListFailed")}` : t("composer.modelCurrent")) : undefined,
              }))}
            />
          ) : (
            model && (
              <span className="dock-model" title={t("composer.model")}>
                <ProviderIcon vendor={vendor} size={14} />
                {model}
              </span>
            )
          )}
          <div className="dock-submit">
            <AnimatePresence mode="popLayout" initial={false}>
            {busy && canSend ? (
              <motion.span key="queue" className="dock-actions" initial={{ opacity: 0, scale: 0.96 }} animate={{ opacity: 1, scale: 1 }} exit={{ opacity: 0, scale: 0.96 }} transition={snappy}>
                <button className="tool-btn" disabled={sending} onClick={() => submit("interrupt")} title={t("composer.interruptHint")}>
                  {t("composer.interrupt")}
                </button>
                <motion.button whileTap={tap} className="btn primary small" disabled={sending} onClick={() => submit("send")} title={t("composer.queueHint")}>
                  {t("composer.queue")}
                </motion.button>
              </motion.span>
            ) : busy && onStop ? (
              <motion.button
                key="stop"
                whileTap={{ scale: 0.92 }}
                className="btn send stop"
                title={t("composer.stop")}
                aria-label={t("composer.stop")}
                onClick={onStop}
                initial={{ opacity: 0, scale: 0.6, rotate: -45 }}
                animate={{ opacity: 1, scale: 1, rotate: 0 }}
                exit={{ opacity: 0, scale: 0.6 }}
                transition={snappy}
              >
                <StopIcon size={13} />
              </motion.button>
            ) : (
              <motion.button
                key="send"
                whileTap={{ scale: 0.92 }}
                className="btn send"
                disabled={!canSend}
                onClick={() => submit("send")}
                aria-label={t("composer.send")}
                initial={{ opacity: 0, scale: 0.6 }}
                animate={{ opacity: 1, scale: 1 }}
                exit={{ opacity: 0, scale: 0.6 }}
                transition={snappy}
              >
                <ArrowUpIcon size={15} stroke={2} />
              </motion.button>
            )}
          </AnimatePresence>
          </div>
          </div>
        </div>
        </div>
        )}
      </div>
    </div>
  );
}
