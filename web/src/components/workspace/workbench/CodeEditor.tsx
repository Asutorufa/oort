import { AnimatePresence } from "motion/react";
import {
  forwardRef,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
  type ReactNode,
} from "react";
import type { LspDiagnostic, NavKind } from "../../../api/workspaceLsp";
import { useT } from "../../../i18n";
import { NO_AUTOFILL_PROPS } from "../../../lib/noAutofill";
import { formatShortcut } from "../../../lib/shortcuts";
import { copyText } from "../../common";
import { useToast } from "../../common/Toast";
import { languageFor } from "../../attachments/codeLines";
import {
  extractWordAt,
  findNavTokenInLine,
  getTabViewState,
  lineTextAt,
  minimalReplacement,
  offsetForLineCol,
  saveTabViewState,
  severityByLine,
} from "./codeNav";
import type { CodePosition, EditorCode } from "./editorCode";
import { EditorContextMenu } from "./EditorContextMenu";
import { EditorFindBar } from "./EditorFindBar";
import { columnAtX, measureTextWidth, popoverStyle, textMetrics } from "./editorGeometry";
import { EditorHoverCard } from "./EditorHoverCard";
import { editorMenu } from "./editorMenu";
import { renderHast, useHighlighter } from "./highlighter";
import { LocationPicker } from "./LocationPicker";
import { RenamePrompt } from "./RenamePrompt";
import { SymbolPalette } from "./SymbolPalette";
import { useContextMenu } from "./useContextMenu";
import { useEditorHover } from "./useEditorHover";
import { computeVisibleWindow, shouldUpdateWindow, type LineWindow } from "./virtualLines";

export interface EditorSelectionRange {
  startLine: number;
  endLine: number;
  text: string;
}

export interface CodeEditorHandle {
  openSearch: () => void;
  focus: () => void;
  jumpToLine: (line: number, col?: number) => void;
  setCursorOffset: (offset: number) => void;
}

interface CodeEditorProps {
  /** Stable tab key used to persist and restore scroll & cursor position across tab switches. */
  viewKey?: string;
  path: string;
  value: string;
  readOnly?: boolean;
  onChange?: (next: string) => void;
  onSave?: () => void;
  onCursorChange?: (pos: { line: number; col: number }) => void;
  onKeyDown?: (e: React.KeyboardEvent<HTMLTextAreaElement>) => void;
  onQuoteSelection?: (sel: EditorSelectionRange) => void;
  /** Custom floating selection toolbar (replaces the default single Quote pill when provided). */
  renderSelectionBar?: (sel: EditorSelectionRange, rangeLabel: string, clear: () => void) => ReactNode;
  /** Navigation and language server features (#268). */
  code?: EditorCode | null;
}

const HIGHLIGHT_CHUNK_LINES = 64;
const MAX_CHUNK_CACHE_ENTRIES = 256;
const NO_DIAGNOSTICS: LspDiagnostic[] = [];

function lineColAt(text: string, offset: number): { line: number; col: number } {
  const before = text.slice(0, offset);
  const lines = before.split("\n");
  return { line: lines.length, col: lines[lines.length - 1].length + 1 };
}

export const CodeEditor = forwardRef<CodeEditorHandle, CodeEditorProps>(function CodeEditor(
  {
    viewKey,
    path,
    value,
    readOnly = false,
    onChange,
    onSave,
    onCursorChange,
    onKeyDown,
    onQuoteSelection,
    renderSelectionBar,
    code = null,
  },
  ref,
) {
  const t = useT();
  const toast = useToast();
  const wrapRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const taRef = useRef<HTMLTextAreaElement>(null);
  const findInputRef = useRef<HTMLInputElement>(null);
  const lastPointerXRef = useRef<number | null>(null);
  const flashTimerRef = useRef<number | null>(null);
  const saveTimerRef = useRef<number | null>(null);
  const pillRafRef = useRef<number | null>(null);
  const lineHeightRef = useRef(20);
  const [lineHeight, setLineHeight] = useState(20);
  const viewportHeightRef = useRef(800);
  const scrollPosRef = useRef({ top: 0, left: 0 });
  const [contentMinWidth, setContentMinWidth] = useState(0);

  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState("");
  const [replaceText, setReplaceText] = useState("");
  const [selection, setSelection] = useState<EditorSelectionRange | null>(null);
  const [pillPos, setPillPos] = useState<{ top: number; left: number } | null>(null);
  const [cmdHeld, setCmdHeld] = useState(false);
  const [flashLine, setFlashLine] = useState<{ line: number; seq: number } | null>(null);
  const [hoverLink, setHoverLink] = useState<{
    line: number;
    leftPx: number;
    widthPx: number;
    lineHeight: number;
    padTop: number;
    padLeft: number;
  } | null>(null);
  const lastMouseRef = useRef<{ x: number; y: number } | null>(null);
  const { menu, setMenu, ref: menuRef } = useContextMenu<{ x: number; y: number }>();
  const [symbolsOpen, setSymbolsOpen] = useState(false);
  const [renaming, setRenaming] = useState<CodePosition | null>(null);
  const chunkCacheRef = useRef<Map<string, ReactNode>>(new Map());

  const lines = useMemo(() => value.split("\n"), [value]);
  const lineCount = lines.length;
  const longestLine = useMemo(() => {
    let longest = "";
    for (let i = 0; i < lines.length; i += 1) {
      if (lines[i].length > longest.length) longest = lines[i];
    }
    return longest;
  }, [lines]);
  const savedInitial = viewKey ? getTabViewState(viewKey) : undefined;
  const [win, setWin] = useState<LineWindow>(() =>
    computeVisibleWindow(savedInitial?.top ?? 0, 800, 20, lineCount),
  );
  const winRef = useRef(win);
  winRef.current = win;
  const pendingRestoreLeftRef = useRef<number | null>(null);

  // Restore saved scroll & selection synchronously before paint when returning to a previously viewed tab.
  useLayoutEffect(() => {
    if (!viewKey) return;
    const saved = getTabViewState(viewKey);
    const scrollEl = scrollRef.current;
    const ta = taRef.current;
    if (!saved || !scrollEl || !ta) return;
    const lh = Number.parseFloat(window.getComputedStyle(ta).lineHeight);
    if (Number.isFinite(lh) && lh > 0) {
      lineHeightRef.current = lh;
      setLineHeight((prev) => (prev === lh ? prev : lh));
    }
    scrollEl.scrollTop = saved.top;
    scrollEl.scrollLeft = saved.left;
    pendingRestoreLeftRef.current = saved.left > 0 ? saved.left : null;
    const maxOffset = value.length;
    const s = Math.min(saved.selStart, maxOffset);
    const e = Math.min(saved.selEnd, maxOffset);
    try {
      ta.setSelectionRange(s, e);
    } catch {
      // Ignore if not focusable yet.
    }
    const vh = scrollEl.clientHeight;
    if (vh > 0) viewportHeightRef.current = vh;
    scrollPosRef.current = { top: saved.top, left: saved.left };
    syncWindow(saved.top, viewportHeightRef.current, true);
    onCursorChange?.(lineColAt(value, e));
    // Only run when mounting / switching to a different tab key.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [viewKey]);

  const language = languageFor(path);
  const highlighter = useHighlighter(language);

  // Clear cached highlighted chunks when switching language or highlighter instance.
  useEffect(() => {
    chunkCacheRef.current.clear();
  }, [language, highlighter]);

  const syncWindow = (scrollTop: number, viewportHeight: number, force = false) => {
    const lh = lineHeightRef.current;
    if (force || shouldUpdateWindow(winRef.current, scrollTop, viewportHeight, lh, lineCount)) {
      const next = computeVisibleWindow(scrollTop, viewportHeight, lh, lineCount);
      if (next.start !== winRef.current.start || next.end !== winRef.current.end) {
        winRef.current = next;
        setWin(next);
      }
    }
  };

  useEffect(() => {
    const scrollEl = scrollRef.current;
    const ta = taRef.current;
    if (!scrollEl || !ta) return;
    const measure = () => {
      const { lineHeight: lh, font, padLeft, padRight } = textMetrics(ta);
      lineHeightRef.current = lh;
      setLineHeight((prev) => (prev === lh ? prev : lh));
      const vh = scrollEl.clientHeight;
      if (vh > 0) viewportHeightRef.current = vh;
      const estimated = Math.ceil(measureTextWidth(longestLine, font) + padLeft + padRight + 16);
      const sw = ta.scrollWidth > ta.clientWidth ? Math.max(ta.scrollWidth + 16, estimated) : estimated;
      setContentMinWidth((prev) => (prev === sw ? prev : sw));
      syncWindow(scrollEl.scrollTop, viewportHeightRef.current, true);
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(scrollEl);
    return () => ro.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [value, lineCount, longestLine]);

  useLayoutEffect(() => {
    const pendingLeft = pendingRestoreLeftRef.current;
    const scrollEl = scrollRef.current;
    if (pendingLeft !== null && scrollEl && contentMinWidth > 0) {
      scrollEl.scrollLeft = pendingLeft;
      pendingRestoreLeftRef.current = null;
    }
  }, [contentMinWidth]);

  /** The character under a client position; `col0` is the line's length when past its end. */
  const locate = (clientX: number, clientY: number) => {
    const scrollEl = scrollRef.current;
    const ta = taRef.current;
    if (!scrollEl || !ta) return null;
    const view = scrollEl.getBoundingClientRect();
    if (clientX < view.left || clientX > view.right || clientY < view.top || clientY > view.bottom) return null;
    const rect = ta.getBoundingClientRect();
    const metrics = textMetrics(ta);
    const relY = clientY - rect.top - metrics.padTop;
    const relX = clientX - rect.left - metrics.padLeft;
    if (relY < 0 || relX < 0) return null;
    const line = Math.floor(relY / metrics.lineHeight) + 1;
    if (line > lineCount) return null;
    const lineText = lines[line - 1];
    return { line, lineText, col0: columnAtX(lineText, relX, metrics.font), metrics };
  };

  const updateHoverLink = (clientX: number, clientY: number, active: boolean) => {
    const at = active && code ? locate(clientX, clientY) : null;
    const span = at && findNavTokenInLine(at.lineText, at.col0);
    if (!at || !span) {
      setHoverLink(null);
      return;
    }
    const { font, lineHeight: lh, padTop, padLeft } = at.metrics;
    setHoverLink({
      line: at.line,
      leftPx: measureTextWidth(at.lineText.slice(0, span.start), font),
      widthPx: measureTextWidth(span.text, font),
      lineHeight: lh,
      padTop,
      padLeft,
    });
  };

  const updateHoverLinkRef = useRef(updateHoverLink);
  updateHoverLinkRef.current = updateHoverLink;

  const diagnostics = code?.lsp?.diagnostics ?? NO_DIAGNOSTICS;
  const hoverCard = useEditorHover({
    locate,
    lookup: code?.features.hover ? code.hover : undefined,
    diagnostics,
  });

  useEffect(() => {
    return () => {
      if (flashTimerRef.current !== null) window.clearTimeout(flashTimerRef.current);
      if (saveTimerRef.current !== null) window.clearTimeout(saveTimerRef.current);
      if (pillRafRef.current !== null) window.cancelAnimationFrame(pillRafRef.current);
    };
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const held = e.metaKey || e.ctrlKey;
      setCmdHeld(held);
      if (!held) {
        setHoverLink(null);
      } else if (lastMouseRef.current) {
        updateHoverLinkRef.current(lastMouseRef.current.x, lastMouseRef.current.y, true);
      }
    };
    const onBlur = () => {
      setCmdHeld(false);
      setHoverLink(null);
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("keyup", onKey);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("keyup", onKey);
      window.removeEventListener("blur", onBlur);
    };
  }, []);

  useImperativeHandle(ref, () => ({
    openSearch: openFind,
    focus: () => taRef.current?.focus(),
    jumpToLine: (line: number, col = 1) => {
      const scrollEl = scrollRef.current;
      const ta = taRef.current;
      if (!scrollEl || !ta) return;
      const clampedLine = Math.max(1, Math.min(line, lineCount));
      const offset = offsetForLineCol(value, clampedLine, col);
      ta.focus({ preventScroll: true });
      ta.setSelectionRange(offset, offset);
      const { lineHeight: lh, padTop } = textMetrics(ta);
      const vh = scrollEl.clientHeight || viewportHeightRef.current;
      viewportHeightRef.current = vh;
      const targetTop = Math.max(0, padTop + (clampedLine - 1) * lh - vh * 0.35);
      scrollEl.scrollTop = targetTop;
      scrollPosRef.current = { top: targetTop, left: scrollEl.scrollLeft };
      if (viewKey) {
        saveTabViewState(viewKey, { top: targetTop, left: scrollEl.scrollLeft, selStart: offset, selEnd: offset });
      }
      syncWindow(targetTop, vh, true);
      onCursorChange?.({ line: clampedLine, col: Math.max(1, col) });
      setFlashLine((prev) => ({ line: clampedLine, seq: (prev?.seq ?? 0) + 1 }));
      if (flashTimerRef.current !== null) window.clearTimeout(flashTimerRef.current);
      flashTimerRef.current = window.setTimeout(() => setFlashLine(null), 1650);
    },
    setCursorOffset: (offset: number) => {
      const ta = taRef.current;
      if (!ta) return;
      const clamped = Math.max(0, Math.min(offset, ta.value.length));
      ta.focus({ preventScroll: true });
      ta.setSelectionRange(clamped, clamped);
      onCursorChange?.(lineColAt(ta.value, clamped));
    },
  }));

  const clampedStart = Math.min(win.start, lineCount);
  const clampedEnd = Math.min(win.end, lineCount);
  // Align the rendered code slice to fixed chunk boundaries so scrolling only mounts/highlights
  // the newly entering 64-line chunk while reusing all overlapping chunk DOM subtrees.
  const firstChunk = Math.floor(clampedStart / HIGHLIGHT_CHUNK_LINES);
  const lastChunk = Math.ceil(clampedEnd / HIGHLIGHT_CHUNK_LINES);
  const codeRenderStart = firstChunk * HIGHLIGHT_CHUNK_LINES;
  const codeRenderEnd = Math.min(lineCount, lastChunk * HIGHLIGHT_CHUNK_LINES);

  const renderedCode = useMemo(() => {
    const cache = chunkCacheRef.current;
    const chunks: ReactNode[] = [];
    for (let c = firstChunk; c < lastChunk; c += 1) {
      const start = c * HIGHLIGHT_CHUNK_LINES;
      const end = Math.min(lineCount, start + HIGHLIGHT_CHUNK_LINES);
      if (start >= end) continue;
      const chunkText = lines.slice(start, end).join("\n");
      let content: ReactNode;
      if (!language || !highlighter || chunkText.length > 40_000) {
        content = chunkText;
      } else {
        const cacheKey = `${language}\0${chunkText}`;
        const hit = cache.get(cacheKey);
        if (hit !== undefined) {
          content = hit;
        } else {
          const nodes = highlighter(chunkText, language);
          content = nodes ? nodes.map(renderHast) : chunkText;
          if (cache.size >= MAX_CHUNK_CACHE_ENTRIES) {
            const oldest = cache.keys().next().value;
            if (oldest !== undefined) cache.delete(oldest);
          }
          cache.set(cacheKey, content);
        }
      }
      chunks.push(
        <span key={c}>
          {content}
          {"\n"}
        </span>,
      );
    }
    return chunks;
  }, [lines, lineCount, firstChunk, lastChunk, language, highlighter]);

  const lineSeverity = useMemo(() => severityByLine(diagnostics), [diagnostics]);
  const showLineDiagnostics = hoverCard.showLine;
  const showLineRef = useRef(showLineDiagnostics);
  showLineRef.current = showLineDiagnostics;

  // Only the visible lines get a mark.
  const gutterNumbers = useMemo(() => {
    const out = [];
    for (let i = clampedStart; i < clampedEnd; i += 1) {
      const ln = i + 1;
      const severity = lineSeverity.get(ln);
      out.push(
        <div
          key={ln}
          className={`wb-code-ln ${flashLine?.line === ln ? "flash" : ""} ${severity ? `has-diag sev-${severity}` : ""}`}
          onClick={severity ? () => showLineRef.current(ln) : undefined}
        >
          {ln}
        </div>,
      );
    }
    return out;
  }, [clampedStart, clampedEnd, flashLine?.line, lineSeverity]);

  /** Style of a popover that belongs to `line`. */
  const placePopover = (line: number, size: { width: number; height: number }, clientX?: number) => {
    const wrap = wrapRef.current;
    const scrollEl = scrollRef.current;
    const ta = taRef.current;
    if (!wrap || !scrollEl || !ta) return { left: 12, top: 48 };
    const rect = wrap.getBoundingClientRect();
    const { lineHeight: lh, padTop } = textMetrics(ta);
    const top = scrollEl.offsetTop + padTop + (line - 1) * lh - scrollEl.scrollTop;
    const anchorX = clientX !== undefined ? clientX - rect.left : (lastPointerXRef.current ?? 56);
    return popoverStyle(rect, { top, bottom: top + lh }, anchorX - 16, size);
  };

  const computePillPos = (
    startLine: number,
    endLine: number,
    pointerClientX?: number,
  ) => {
    const wrap = wrapRef.current;
    const scrollEl = scrollRef.current;
    const ta = taRef.current;
    if (!wrap || !scrollEl || !ta) return null;
    const wrapRect = wrap.getBoundingClientRect();
    const { lineHeight: lh, padTop } = textMetrics(ta);
    const surfaceTop = scrollEl.offsetTop;

    const popHeight = 40;
    const popWidth = Math.min(renderSelectionBar ? 280 : 220, Math.max(120, wrapRect.width - 24));
    const offsetX = renderSelectionBar ? -110 : -80;
    const minLeft = renderSelectionBar ? 12 : 52;

    let top = surfaceTop + padTop + endLine * lh - scrollEl.scrollTop + 6;
    const maxTop = Math.max(surfaceTop + 8, wrapRect.height - popHeight - 8);
    if (top > maxTop) {
      // Flip above anchor line if near the bottom edge.
      const above = surfaceTop + padTop + (startLine - 1) * lh - scrollEl.scrollTop - popHeight - 4;
      top = above >= surfaceTop + 6 ? above : maxTop;
    }
    top = Math.max(surfaceTop + 6, Math.min(maxTop, top));

    let anchorX = 56;
    if (pointerClientX !== undefined) {
      anchorX = pointerClientX - wrapRect.left;
      lastPointerXRef.current = anchorX;
    } else if (lastPointerXRef.current !== null) {
      anchorX = lastPointerXRef.current;
    }
    const maxLeft = Math.max(minLeft, wrapRect.width - popWidth - 12);
    const left = Math.max(minLeft, Math.min(maxLeft, anchorX + offsetX));
    return { top, left };
  };

  const scheduleSaveViewState = () => {
    if (!viewKey) return;
    if (saveTimerRef.current !== null) window.clearTimeout(saveTimerRef.current);
    saveTimerRef.current = window.setTimeout(() => {
      saveTimerRef.current = null;
      const scrollEl = scrollRef.current;
      const ta = taRef.current;
      if (!scrollEl || !ta) return;
      saveTabViewState(viewKey, {
        top: scrollEl.scrollTop,
        left: scrollEl.scrollLeft,
        selStart: ta.selectionStart,
        selEnd: ta.selectionEnd,
      });
    }, 150);
  };

  const handleScroll = () => {
    const scrollEl = scrollRef.current;
    if (!scrollEl) return;
    const top = scrollEl.scrollTop;
    const left = scrollEl.scrollLeft;
    scrollPosRef.current = { top, left };
    syncWindow(top, viewportHeightRef.current);
    scheduleSaveViewState();
    hoverCard.dismiss();
    if (selection && pillRafRef.current === null) {
      pillRafRef.current = window.requestAnimationFrame(() => {
        pillRafRef.current = null;
        setPillPos(computePillPos(selection.startLine, selection.endLine));
      });
    }
  };

  /** The place at `offset`, for a code request. */
  const positionAt = (offset: number): CodePosition => {
    const pos = lineColAt(value, offset);
    return { ...pos, symbol: extractWordAt(value, offset), lineText: lineTextAt(value, pos.line) };
  };
  const caret = () => positionAt(taRef.current?.selectionEnd ?? 0);

  const navigate = (kind: NavKind, at: CodePosition, pointerClientX?: number) => {
    if (!code) return;
    if (pointerClientX !== undefined) {
      const wrapRect = wrapRef.current?.getBoundingClientRect();
      lastPointerXRef.current = wrapRect ? pointerClientX - wrapRect.left : pointerClientX;
    }
    hoverCard.dismiss();
    code.navigate(kind, at);
  };

  /** Types `text` over the range so that it can be undone. */
  const replaceRange = (start: number, end: number, text: string) => {
    const ta = taRef.current;
    if (!ta || readOnly || !onChange) return;
    ta.focus({ preventScroll: true });
    ta.setSelectionRange(start, end);
    const done = text ? document.execCommand("insertText", false, text) : document.execCommand("delete");
    if (!done) onChange(value.slice(0, start) + text + value.slice(end));
  };

  const valueRef = useRef(value);
  valueRef.current = value;
  const formatDocument = async () => {
    if (!code || readOnly) return;
    const before = value;
    const next = await code.format();
    // Typing went on in the meantime: the result is for another text.
    if (next === null || valueRef.current !== before) return;
    const ta = taRef.current;
    const at = lineColAt(before, ta?.selectionStart ?? 0);
    // The textarea holds `\n` line ends whatever the file has.
    const change = minimalReplacement(ta?.value ?? before, next.replaceAll("\r\n", "\n"));
    if (!change) return;
    replaceRange(change.start, change.end, change.text);
    const offset = offsetForLineCol(next.replaceAll("\r\n", "\n"), at.line, at.col);
    requestAnimationFrame(() => ta?.setSelectionRange(offset, offset));
  };

  const startRename = async () => {
    if (!code || readOnly) return;
    const at = caret();
    if (at.symbol && (await code.canRename(at)) && valueRef.current === value) setRenaming(at);
  };

  const paste = async () => {
    const ta = taRef.current;
    if (!ta) return;
    try {
      const text = await navigator.clipboard.readText();
      if (text) replaceRange(ta.selectionStart, ta.selectionEnd, text);
    } catch {
      // Reading needs a secure context and the user's permission.
      toast(t("wb.pasteBlocked", { keys: formatShortcut({ key: "v", mod: true }) }), "warn");
    }
  };

  const openFind = () => {
    setFindOpen(true);
    requestAnimationFrame(() => findInputRef.current?.focus());
  };

  const canSymbols = !!code && (code.features.document_symbols || code.features.workspace_symbols);

  const openMenu = (e: MouseEvent<HTMLTextAreaElement>) => {
    // Touch keeps the system's selection menu, and Shift the browser's.
    const touch = (e.nativeEvent as PointerEvent).pointerType === "touch";
    if (!code || touch || e.shiftKey) return;
    e.preventDefault();
    hoverCard.dismiss();
    code.dismiss();
    const ta = e.currentTarget;
    const at = locate(e.clientX, e.clientY);
    if (at) {
      const offset = offsetForLineCol(value, at.line, at.col0 + 1);
      // A click on the selection is about the selection.
      if (offset < ta.selectionStart || offset > ta.selectionEnd || ta.selectionStart === ta.selectionEnd) {
        ta.setSelectionRange(offset, offset);
      }
      updateSelection(e.clientX);
    }
    setMenu({ x: e.clientX, y: e.clientY + 2 });
  };

  /** Runs in the editor, which the menu took the focus from. */
  const inEditor = (run: () => void) => () => {
    taRef.current?.focus({ preventScroll: true });
    run();
  };

  const menuGroups = () => {
    if (!code) return [];
    const at = caret();
    return editorMenu({
      t,
      code,
      at,
      readOnly,
      hasSelection: !!selection,
      navigate: (kind) => inEditor(() => navigate(kind, at)),
      openSymbols: canSymbols ? () => setSymbolsOpen(true) : undefined,
      rename: () => void startRename(),
      format: () => void formatDocument(),
      cut: inEditor(() => document.execCommand("cut")),
      copy: inEditor(() => document.execCommand("copy")),
      paste: inEditor(() => void paste()),
      selectAll: inEditor(() => {
        taRef.current?.select();
        updateSelection();
      }),
      find: openFind,
      save: onSave && inEditor(onSave),
      quote: onQuoteSelection && (() => selection && onQuoteSelection(selection)),
      copyPath: () => void copyText(path).then(() => toast(t("wb.copied"))),
    });
  };

  const updateSelection = (pointerClientX?: number) => {
    const scrollEl = scrollRef.current;
    const ta = taRef.current;
    if (!ta) return;
    const start = ta.selectionStart;
    const end = ta.selectionEnd;
    if (viewKey) {
      saveTabViewState(viewKey, {
        top: scrollEl?.scrollTop ?? scrollPosRef.current.top,
        left: scrollEl?.scrollLeft ?? scrollPosRef.current.left,
        selStart: start,
        selEnd: end,
      });
    }
    onCursorChange?.(lineColAt(value, end));
    if (end > start) {
      const s = lineColAt(value, start).line;
      const e = lineColAt(value, end).line;
      setSelection({ startLine: s, endLine: e, text: value.slice(start, end) });
      setPillPos(computePillPos(s, e, pointerClientX));
    } else {
      setSelection(null);
      setPillPos(null);
    }
  };

  const jumpToMatch = (forward = true) => {
    const scrollEl = scrollRef.current;
    const ta = taRef.current;
    const q = findQuery;
    if (!scrollEl || !ta || !q) return;
    const lower = value.toLowerCase();
    const needle = q.toLowerCase();
    const from = forward ? ta.selectionEnd : Math.max(0, ta.selectionStart - 1);
    let idx = forward ? lower.indexOf(needle, from) : lower.lastIndexOf(needle, from);
    if (idx === -1) {
      idx = forward ? lower.indexOf(needle) : lower.lastIndexOf(needle);
    }
    if (idx !== -1) {
      ta.focus({ preventScroll: true });
      ta.setSelectionRange(idx, idx + q.length);
      const matchLine = lineColAt(value, idx).line;
      const lh = lineHeightRef.current;
      const vh = scrollEl.clientHeight || viewportHeightRef.current;
      viewportHeightRef.current = vh;
      const targetTop = Math.max(0, 12 + (matchLine - 1) * lh - vh * 0.35);
      scrollEl.scrollTop = targetTop;
      scrollPosRef.current = { top: targetTop, left: scrollEl.scrollLeft };
      syncWindow(targetTop, vh, true);
      updateSelection();
    }
  };

  const replaceAllMatches = () => {
    if (readOnly || !findQuery || !onChange) return;
    onChange(value.split(findQuery).join(replaceText));
  };

  const rangeLabel = selection
    ? selection.startLine === selection.endLine
      ? `L${selection.startLine}`
      : `L${selection.startLine}–L${selection.endLine}`
    : "";

  return (
    <div ref={wrapRef} className="wb-cm-wrap">
      {findOpen && (
        <EditorFindBar
          inputRef={findInputRef}
          readOnly={readOnly}
          query={findQuery}
          onQueryChange={setFindQuery}
          replacement={replaceText}
          onReplacementChange={setReplaceText}
          onFind={jumpToMatch}
          onReplaceAll={replaceAllMatches}
          onClose={(refocus) => {
            setFindOpen(false);
            if (refocus) taRef.current?.focus();
          }}
        />
      )}

      <div ref={scrollRef} className="wb-code-surface" onScroll={handleScroll}>
        <div
          className="wb-code-stage"
          style={{
            height: lineCount * lineHeight + 72,
            minWidth: contentMinWidth > 0 ? contentMinWidth + 44 : undefined,
          }}
        >
          <div className="wb-code-gutter mono" aria-hidden="true">
            <div
              style={{
                paddingTop: clampedStart * lineHeight,
                paddingBottom: Math.max(0, lineCount - clampedEnd) * lineHeight + 48,
              }}
            >
              {gutterNumbers}
            </div>
          </div>
          <div className="wb-code-layers">
            <pre className="wb-code-pre mono" aria-hidden="true">
              <code
                style={{
                  display: "block",
                  paddingTop: codeRenderStart * lineHeight,
                  paddingBottom: Math.max(0, lineCount - codeRenderEnd) * lineHeight + 48,
                }}
              >
                {renderedCode}
              </code>
            </pre>
            {flashLine && (
              <div
                key={flashLine.seq}
                className="wb-code-flash-line"
                aria-hidden="true"
                style={{
                  top: 12 + (flashLine.line - 1) * lineHeight,
                  height: lineHeight,
                }}
              />
            )}
            {hoverLink && (
              <span
                className="wb-code-link-underline"
                aria-hidden="true"
                style={{
                  top: hoverLink.padTop + (hoverLink.line - 1) * hoverLink.lineHeight,
                  left: hoverLink.padLeft + hoverLink.leftPx,
                  width: hoverLink.widthPx,
                  height: hoverLink.lineHeight,
                }}
              />
            )}
            <textarea
              ref={taRef}
              {...NO_AUTOFILL_PROPS}
              className={`wb-code-ta mono ${cmdHeld && hoverLink ? "cmd-nav" : ""}`}
              value={value}
              readOnly={readOnly}
              spellCheck={false}
              autoCapitalize="off"
              autoCorrect="off"
              onMouseMove={(e) => {
                lastMouseRef.current = { x: e.clientX, y: e.clientY };
                const held = e.metaKey || e.ctrlKey;
                if (held !== cmdHeld) setCmdHeld(held);
                updateHoverLink(e.clientX, e.clientY, held);
                // Not while selecting, or over an open popover's business.
                if (code && e.buttons === 0 && !code.picker && !menu) hoverCard.move(e.clientX, e.clientY);
              }}
              onMouseLeave={() => {
                lastMouseRef.current = null;
                setHoverLink(null);
                hoverCard.leave();
              }}
              onContextMenu={openMenu}
              onChange={(e) => {
                code?.dismiss();
                hoverCard.dismiss();
                onChange?.(e.target.value);
              }}
              onSelect={() => updateSelection()}
              onKeyUp={() => updateSelection()}
              onMouseUp={(e) => updateSelection(e.clientX)}
              onClick={(e) => {
                hoverCard.dismiss();
                if ((e.metaKey || e.ctrlKey) && code) {
                  const ta = e.currentTarget;
                  if (ta.selectionStart === ta.selectionEnd) {
                    navigate("definition", positionAt(ta.selectionStart), e.clientX);
                  }
                } else {
                  code?.dismiss();
                }
              }}
              onKeyDown={(e) => {
                onKeyDown?.(e);
                if (e.defaultPrevented) return;
                const mod = e.metaKey || e.ctrlKey;
                if (e.key === "Escape" && (code?.picker || code?.busy || hoverCard.hover)) {
                  e.preventDefault();
                  code?.dismiss();
                  hoverCard.dismiss();
                  return;
                }
                if (e.key === "F12" && code) {
                  e.preventDefault();
                  navigate(
                    e.shiftKey ? "references" : mod && code.features.implementation ? "implementation" : "definition",
                    caret(),
                  );
                  return;
                }
                if (e.key === "F2" && code?.features.rename && !readOnly) {
                  e.preventDefault();
                  void startRename();
                  return;
                }
                // `code`: with Alt, `key` is another character on macOS.
                if (e.code === "KeyF" && e.altKey && e.shiftKey && code?.features.formatting && !readOnly) {
                  e.preventDefault();
                  void formatDocument();
                  return;
                }
                if (mod && e.shiftKey && e.key.toLowerCase() === "o" && canSymbols) {
                  e.preventDefault();
                  setSymbolsOpen(true);
                  return;
                }
                if (e.altKey && e.key === "ArrowLeft" && code?.back) {
                  e.preventDefault();
                  code.back();
                  return;
                }
                if (e.altKey && e.key === "ArrowRight" && code?.forward) {
                  e.preventDefault();
                  code.forward();
                  return;
                }
                if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
                  e.preventDefault();
                  onSave?.();
                  return;
                }
                if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "f") {
                  e.preventDefault();
                  openFind();
                  return;
                }
                if (e.key === "Tab" && !readOnly && onChange) {
                  e.preventDefault();
                  const ta = e.currentTarget;
                  const s = ta.selectionStart;
                  const end = ta.selectionEnd;
                  const next = `${value.slice(0, s)}  ${value.slice(end)}`;
                  onChange(next);
                  requestAnimationFrame(() => {
                    ta.setSelectionRange(s + 2, s + 2);
                  });
                }
              }}
            />
          </div>
        </div>
      </div>

      {selection && pillPos && (renderSelectionBar || onQuoteSelection) && !code?.picker && !menu && !renaming && (
        renderSelectionBar ? (
          <div
            className="wb-selection-pop"
            style={{ top: pillPos.top, left: pillPos.left }}
            onMouseDown={(e) => e.preventDefault()}
          >
            {renderSelectionBar(selection, rangeLabel, () => {
              const ta = taRef.current;
              if (ta) ta.setSelectionRange(ta.selectionEnd, ta.selectionEnd);
              setSelection(null);
              setPillPos(null);
            })}
          </div>
        ) : (
          <button
            type="button"
            className="wb-quote-pill"
            style={{ top: pillPos.top, left: pillPos.left }}
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => onQuoteSelection!(selection)}
          >
            {t("wb.quoteSelection", { range: rangeLabel })}
          </button>
        )
      )}

      {code?.picker && (
        <LocationPicker
          state={code.picker}
          style={placePopover(code.picker.at.line, { width: 460, height: 260 })}
          onPick={code.pick}
          onDismiss={(refocus) => {
            code.dismiss();
            if (refocus) taRef.current?.focus({ preventScroll: true });
          }}
        />
      )}

      {code && hoverCard.hover && !menu && (
        <EditorHoverCard
          style={placePopover(hoverCard.hover.line, { width: 520, height: 320 }, hoverCard.hover.clientX)}
          contents={hoverCard.hover.contents}
          diagnostics={hoverCard.hover.diagnostics}
          onSendDiagnostics={(found) => {
            hoverCard.dismiss();
            code.sendDiagnostics(found);
          }}
          onMouseEnter={hoverCard.keep}
          onMouseLeave={hoverCard.leave}
        />
      )}

      {code && renaming && (
        <RenamePrompt
          symbol={renaming.symbol}
          style={placePopover(renaming.line, { width: 260, height: 44 })}
          onRename={(next) => code.rename(renaming, next)}
          onClose={() => {
            setRenaming(null);
            taRef.current?.focus({ preventScroll: true });
          }}
        />
      )}

      {code && symbolsOpen && (
        <SymbolPalette
          canOutline={code.features.document_symbols}
          canSearch={code.features.workspace_symbols}
          load={code.symbols}
          onPick={(symbol) => {
            setSymbolsOpen(false);
            code.openSymbol(symbol, caret());
          }}
          onClose={() => {
            setSymbolsOpen(false);
            taRef.current?.focus({ preventScroll: true });
          }}
        />
      )}

      <AnimatePresence>{menu && (
        <EditorContextMenu
          key="menu"
          menuRef={menuRef}
          x={menu.x}
          y={menu.y}
          groups={menuGroups()}
          onClose={() => {
            setMenu(null);
            taRef.current?.focus({ preventScroll: true });
          }}
        />
      )}</AnimatePresence>
    </div>
  );
});
