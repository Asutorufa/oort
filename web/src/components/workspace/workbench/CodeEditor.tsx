import {
  forwardRef,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type { DefinitionLocation } from "../../../api/workspaceWorkbench";
import { XIcon } from "../../../brand/Icons";
import { useT } from "../../../i18n";
import { NO_AUTOFILL_PROPS } from "../../../lib/noAutofill";
import { languageFor } from "../../attachments/codeLines";
import {
  extractWordAt,
  findNavTokenInLine,
  getTabViewState,
  lineTextAt,
  offsetForLineCol,
  saveTabViewState,
} from "./codeNav";
import { renderHast, useHighlighter } from "./highlighter";
import { computeVisibleWindow, shouldUpdateWindow, type LineWindow } from "./virtualLines";

export interface EditorSelectionRange {
  startLine: number;
  endLine: number;
  text: string;
}

export interface GotoDefinitionRequest {
  line: number;
  col: number;
  symbol: string;
  lineText: string;
}

export interface CodeEditorHandle {
  openSearch: () => void;
  focus: () => void;
  jumpToLine: (line: number, col?: number) => void;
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
  onQuoteSelection?: (sel: EditorSelectionRange) => void;
  onGotoDefinition?: (req: GotoDefinitionRequest) => void;
  onNavBack?: () => void;
  onNavForward?: () => void;
  definitions?: { items: DefinitionLocation[]; anchorLine: number } | null;
  onPickDefinition?: (loc: DefinitionLocation) => void;
  onDismissDefinitions?: () => void;
}

const HIGHLIGHT_CHUNK_LINES = 64;
const MAX_CHUNK_CACHE_ENTRIES = 256;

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
    onQuoteSelection,
    onGotoDefinition,
    onNavBack,
    onNavForward,
    definitions,
    onPickDefinition,
    onDismissDefinitions,
  },
  ref,
) {
  const t = useT();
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
  const measureCtxRef = useRef<CanvasRenderingContext2D | null>(null);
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
      const cs = window.getComputedStyle(ta);
      const lh = Number.parseFloat(cs.lineHeight);
      if (Number.isFinite(lh) && lh > 0) {
        lineHeightRef.current = lh;
        setLineHeight((prev) => (prev === lh ? prev : lh));
      }
      const vh = scrollEl.clientHeight;
      if (vh > 0) viewportHeightRef.current = vh;
      const font = cs.font || `${cs.fontSize} ${cs.fontFamily}`;
      const padLeft = Number.parseFloat(cs.paddingLeft) || 14;
      const padRight = Number.parseFloat(cs.paddingRight) || 14;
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

  const measureTextWidth = (text: string, font: string): number => {
    if (!measureCtxRef.current) {
      measureCtxRef.current = document.createElement("canvas").getContext("2d");
    }
    const ctx = measureCtxRef.current;
    if (!ctx) return text.length * 7.5;
    ctx.font = font;
    // Match CSS `tab-size: 2` on `.wb-code-pre` / `.wb-code-ta`.
    return ctx.measureText(text.replaceAll("\t", "  ")).width;
  };

  const updateHoverLink = (clientX: number, clientY: number, active: boolean) => {
    if (!active || !onGotoDefinition) {
      setHoverLink(null);
      return;
    }
    const scrollEl = scrollRef.current;
    const ta = taRef.current;
    if (!scrollEl || !ta) {
      setHoverLink(null);
      return;
    }
    const viewRect = scrollEl.getBoundingClientRect();
    if (
      clientX < viewRect.left ||
      clientX > viewRect.right ||
      clientY < viewRect.top ||
      clientY > viewRect.bottom
    ) {
      setHoverLink(null);
      return;
    }
    const rect = ta.getBoundingClientRect();
    const cs = window.getComputedStyle(ta);
    const lh = Number.parseFloat(cs.lineHeight) || 20;
    const padTop = Number.parseFloat(cs.paddingTop) || 12;
    const padLeft = Number.parseFloat(cs.paddingLeft) || 14;
    const font = cs.font || `${cs.fontSize} ${cs.fontFamily}`;

    const relY = clientY - rect.top - padTop;
    const relX = clientX - rect.left - padLeft;
    if (relY < 0 || relX < 0) {
      setHoverLink(null);
      return;
    }
    const line = Math.floor(relY / lh) + 1;
    const lineText = lineTextAt(value, line);
    if (!lineText) {
      setHoverLink(null);
      return;
    }
    // Map relX to character index on this line using measured character widths.
    let col0 = -1;
    const chW = Math.max(4, measureTextWidth("M", font));
    let guess = Math.min(lineText.length - 1, Math.max(0, Math.floor(relX / chW)));
    while (guess > 0 && measureTextWidth(lineText.slice(0, guess), font) > relX) guess -= 1;
    while (guess < lineText.length && measureTextWidth(lineText.slice(0, guess + 1), font) <= relX) {
      guess += 1;
    }
    if (guess >= 0 && guess < lineText.length) col0 = guess;

    const span = findNavTokenInLine(lineText, col0);
    if (!span) {
      setHoverLink(null);
      return;
    }
    const leftPx = measureTextWidth(lineText.slice(0, span.start), font);
    const widthPx = measureTextWidth(span.text, font);
    setHoverLink({ line, leftPx, widthPx, lineHeight: lh, padTop, padLeft });
  };

  const updateHoverLinkRef = useRef(updateHoverLink);
  updateHoverLinkRef.current = updateHoverLink;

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
    openSearch: () => {
      setFindOpen(true);
      requestAnimationFrame(() => findInputRef.current?.focus());
    },
    focus: () => taRef.current?.focus(),
    jumpToLine: (line: number, col = 1) => {
      const scrollEl = scrollRef.current;
      const ta = taRef.current;
      if (!scrollEl || !ta) return;
      const clampedLine = Math.max(1, Math.min(line, lineCount));
      const offset = offsetForLineCol(value, clampedLine, col);
      ta.focus({ preventScroll: true });
      ta.setSelectionRange(offset, offset);
      const cs = window.getComputedStyle(ta);
      const lh = Number.parseFloat(cs.lineHeight) || 20;
      const padTop = Number.parseFloat(cs.paddingTop) || 12;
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

  const gutterNumbers = useMemo(() => {
    const out = [];
    for (let i = clampedStart; i < clampedEnd; i += 1) {
      const ln = i + 1;
      out.push(
        <div key={ln} className={`wb-code-ln ${flashLine?.line === ln ? "flash" : ""}`}>
          {ln}
        </div>,
      );
    }
    return out;
  }, [clampedStart, clampedEnd, flashLine?.line]);

  const computePillPos = (
    startLine: number,
    endLine: number,
    pointerClientX?: number,
    opts?: { popWidth?: number; popHeight?: number; offsetX?: number; minLeft?: number },
  ) => {
    const wrap = wrapRef.current;
    const scrollEl = scrollRef.current;
    const ta = taRef.current;
    if (!wrap || !scrollEl || !ta) return null;
    const wrapRect = wrap.getBoundingClientRect();
    const cs = window.getComputedStyle(ta);
    const lh = Number.parseFloat(cs.lineHeight) || 20;
    const padTop = Number.parseFloat(cs.paddingTop) || 12;
    const surfaceTop = scrollEl.offsetTop;

    const popHeight = opts?.popHeight ?? 40;
    const popWidth = Math.min(opts?.popWidth ?? 220, Math.max(120, wrapRect.width - 24));
    const offsetX = opts?.offsetX ?? -80;
    const minLeft = opts?.minLeft ?? 52;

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
    if (selection && pillRafRef.current === null) {
      pillRafRef.current = window.requestAnimationFrame(() => {
        pillRafRef.current = null;
        setPillPos(computePillPos(selection.startLine, selection.endLine));
      });
    }
  };

  const triggerGoto = (offset: number, pointerClientX?: number) => {
    if (!onGotoDefinition) return;
    if (pointerClientX !== undefined) {
      const wrapRect = wrapRef.current?.getBoundingClientRect();
      lastPointerXRef.current = wrapRect ? pointerClientX - wrapRect.left : pointerClientX;
    }
    const pos = lineColAt(value, offset);
    const symbol = extractWordAt(value, offset);
    const lineText = lineTextAt(value, pos.line);
    onGotoDefinition({ line: pos.line, col: pos.col, symbol, lineText });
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
        <div className="wb-find-bar">
          <input
            ref={findInputRef}
            type="text"
            {...NO_AUTOFILL_PROPS}
            value={findQuery}
            onChange={(e) => setFindQuery(e.target.value)}
            placeholder="Find…"
            onKeyDown={(e) => {
              if (e.key === "Enter") jumpToMatch(!e.shiftKey);
              if (e.key === "Escape") {
                setFindOpen(false);
                taRef.current?.focus();
              }
            }}
          />
          {!readOnly && (
            <input
              type="text"
              {...NO_AUTOFILL_PROPS}
              value={replaceText}
              onChange={(e) => setReplaceText(e.target.value)}
              placeholder="Replace…"
            />
          )}
          <button type="button" className="wb-btn-outline" onClick={() => jumpToMatch(false)}>
            ↑
          </button>
          <button type="button" className="wb-btn-outline" onClick={() => jumpToMatch(true)}>
            ↓
          </button>
          {!readOnly && (
            <button type="button" className="wb-btn-outline" onClick={replaceAllMatches}>
              All
            </button>
          )}
          <button type="button" className="wb-icon-btn" onClick={() => setFindOpen(false)}>
            ×
          </button>
        </div>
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
              }}
              onMouseLeave={() => {
                lastMouseRef.current = null;
                setHoverLink(null);
              }}
              onChange={(e) => {
                onDismissDefinitions?.();
                onChange?.(e.target.value);
              }}
              onSelect={() => updateSelection()}
              onKeyUp={() => updateSelection()}
              onMouseUp={(e) => updateSelection(e.clientX)}
              onClick={(e) => {
                if ((e.metaKey || e.ctrlKey) && onGotoDefinition) {
                  const ta = e.currentTarget;
                  if (ta.selectionStart === ta.selectionEnd) {
                    triggerGoto(ta.selectionStart, e.clientX);
                  }
                } else {
                  onDismissDefinitions?.();
                }
              }}
              onKeyDown={(e) => {
                if (e.key === "Escape" && definitions) {
                  e.preventDefault();
                  onDismissDefinitions?.();
                  return;
                }
                if (e.key === "F12" && onGotoDefinition) {
                  e.preventDefault();
                  triggerGoto(e.currentTarget.selectionStart);
                  return;
                }
                if (e.altKey && e.key === "ArrowLeft" && onNavBack) {
                  e.preventDefault();
                  onNavBack();
                  return;
                }
                if (e.altKey && e.key === "ArrowRight" && onNavForward) {
                  e.preventDefault();
                  onNavForward();
                  return;
                }
                if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
                  e.preventDefault();
                  onSave?.();
                  return;
                }
                if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "f") {
                  e.preventDefault();
                  setFindOpen(true);
                  requestAnimationFrame(() => findInputRef.current?.focus());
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

      {selection && pillPos && onQuoteSelection && !definitions && (
        <button
          type="button"
          className="wb-quote-pill"
          style={{ top: pillPos.top, left: pillPos.left }}
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => onQuoteSelection(selection)}
        >
          {t("wb.quoteSelection", { range: rangeLabel })}
        </button>
      )}

      {definitions && definitions.items.length > 0 && (() => {
        const pos = computePillPos(definitions.anchorLine, definitions.anchorLine, undefined, {
          popWidth: 460,
          popHeight: 248,
          offsetX: -16,
          minLeft: 12,
        }) ?? { top: 48, left: 56 };
        return (
          <div className="wb-def-pop" style={{ top: pos.top, left: pos.left }} role="listbox">
            <div className="wb-def-head">
              <span>{t("wb.definitionsCount", { count: definitions.items.length })}</span>
              <button
                type="button"
                className="wb-icon-btn"
                aria-label={t("wb.close")}
                onClick={onDismissDefinitions}
              >
                <XIcon size={12} />
              </button>
            </div>
            <div className="wb-def-list">
              {definitions.items.map((loc, idx) => (
                <button
                  key={`${loc.root}:${loc.path}:${loc.line}:${idx}`}
                  type="button"
                  role="option"
                  className="wb-def-item"
                  onClick={() => onPickDefinition?.(loc)}
                >
                  <span className="wb-def-loc mono">
                    {loc.root ? `${loc.root}/` : ""}
                    {loc.path}:{loc.line}
                  </span>
                  {loc.preview && <span className="wb-def-preview mono">{loc.preview}</span>}
                </button>
              ))}
            </div>
          </div>
        );
      })()}
    </div>
  );
});
