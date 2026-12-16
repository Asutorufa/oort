import { forwardRef, useDeferredValue, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState } from "react";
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
  const surfaceRef = useRef<HTMLDivElement>(null);
  const taRef = useRef<HTMLTextAreaElement>(null);
  const preRef = useRef<HTMLPreElement>(null);
  const gutterRef = useRef<HTMLDivElement>(null);
  const findInputRef = useRef<HTMLInputElement>(null);
  const lastPointerXRef = useRef<number | null>(null);
  const flashTimerRef = useRef<number | null>(null);
  const saveTimerRef = useRef<number | null>(null);
  const flashElRef = useRef<HTMLDivElement>(null);
  const hoverElRef = useRef<HTMLSpanElement>(null);
  const scrollRafRef = useRef<number | null>(null);
  const lineHeightRef = useRef(20);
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

  const lines = useMemo(() => value.split("\n"), [value]);
  const lineCount = lines.length;
  const savedInitial = viewKey ? getTabViewState(viewKey) : undefined;
  const [win, setWin] = useState<LineWindow>(() =>
    computeVisibleWindow(savedInitial?.top ?? 0, 800, 20, lineCount),
  );
  const winRef = useRef(win);
  winRef.current = win;

  // Restore saved scroll & selection synchronously before paint when returning to a previously viewed tab.
  useLayoutEffect(() => {
    if (!viewKey) return;
    const saved = getTabViewState(viewKey);
    const ta = taRef.current;
    if (!saved || !ta) return;
    const lh = Number.parseFloat(window.getComputedStyle(ta).lineHeight);
    if (Number.isFinite(lh) && lh > 0) lineHeightRef.current = lh;
    ta.scrollTop = saved.top;
    ta.scrollLeft = saved.left;
    const maxOffset = value.length;
    const s = Math.min(saved.selStart, maxOffset);
    const e = Math.min(saved.selEnd, maxOffset);
    try {
      ta.setSelectionRange(s, e);
    } catch {
      // Ignore if not focusable yet.
    }
    const vh = ta.clientHeight;
    if (vh > 0) viewportHeightRef.current = vh;
    scrollPosRef.current = { top: saved.top, left: saved.left };
    syncWindow(saved.top, viewportHeightRef.current, true);
    applyScrollSync(saved.top, saved.left);
    onCursorChange?.(lineColAt(value, e));
    // Only run when mounting / switching to a different tab key.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [viewKey]);

  const language = languageFor(path);
  const highlighter = useHighlighter(language);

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
    const ta = taRef.current;
    if (!ta) return;
    const measure = () => {
      const lh = Number.parseFloat(window.getComputedStyle(ta).lineHeight);
      if (Number.isFinite(lh) && lh > 0) lineHeightRef.current = lh;
      const vh = ta.clientHeight;
      if (vh > 0) viewportHeightRef.current = vh;
      const sw = ta.scrollWidth;
      setContentMinWidth((prev) => (prev === sw ? prev : sw));
      syncWindow(ta.scrollTop, viewportHeightRef.current, true);
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(ta);
    return () => ro.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [value, lineCount]);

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
    const ta = taRef.current;
    if (!ta) {
      setHoverLink(null);
      return;
    }
    const rect = ta.getBoundingClientRect();
    if (clientX < rect.left || clientX > rect.right || clientY < rect.top || clientY > rect.bottom) {
      setHoverLink(null);
      return;
    }
    const cs = window.getComputedStyle(ta);
    const lh = Number.parseFloat(cs.lineHeight) || 20;
    const padTop = Number.parseFloat(cs.paddingTop) || 12;
    const padLeft = Number.parseFloat(cs.paddingLeft) || 14;
    const font = cs.font || `${cs.fontSize} ${cs.fontFamily}`;

    const relY = clientY - rect.top + ta.scrollTop - padTop;
    const relX = clientX - rect.left + ta.scrollLeft - padLeft;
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
      if (scrollRafRef.current !== null) window.cancelAnimationFrame(scrollRafRef.current);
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
      const ta = taRef.current;
      if (!ta) return;
      const clampedLine = Math.max(1, Math.min(line, lineCount));
      const offset = offsetForLineCol(value, clampedLine, col);
      ta.focus();
      ta.setSelectionRange(offset, offset);
      const cs = window.getComputedStyle(ta);
      const lh = Number.parseFloat(cs.lineHeight) || 20;
      const padTop = Number.parseFloat(cs.paddingTop) || 12;
      const targetTop = Math.max(0, padTop + (clampedLine - 1) * lh - ta.clientHeight * 0.35);
      ta.scrollTop = targetTop;
      scrollPosRef.current = { top: targetTop, left: ta.scrollLeft };
      if (viewKey) {
        saveTabViewState(viewKey, { top: targetTop, left: ta.scrollLeft, selStart: offset, selEnd: offset });
      }
      const vh = ta.clientHeight || viewportHeightRef.current;
      viewportHeightRef.current = vh;
      syncWindow(targetTop, vh, true);
      applyScrollSync(targetTop, ta.scrollLeft);
      onCursorChange?.({ line: clampedLine, col: Math.max(1, col) });
      setFlashLine((prev) => ({ line: clampedLine, seq: (prev?.seq ?? 0) + 1 }));
      if (flashTimerRef.current !== null) window.clearTimeout(flashTimerRef.current);
      flashTimerRef.current = window.setTimeout(() => setFlashLine(null), 1650);
    },
  }));

  const clampedStart = Math.min(win.start, lineCount);
  const clampedEnd = Math.min(win.end, lineCount);
  const visibleText = useMemo(
    () => lines.slice(clampedStart, clampedEnd).join("\n"),
    [lines, clampedStart, clampedEnd],
  );
  const deferredVisibleText = useDeferredValue(visibleText);
  const renderedCode = useMemo(() => {
    if (!language || !highlighter || deferredVisibleText.length > 120_000) {
      return visibleText;
    }
    const nodes = highlighter(deferredVisibleText, language);
    return nodes ? nodes.map(renderHast) : visibleText;
  }, [deferredVisibleText, visibleText, language, highlighter]);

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

  const computePillPos = (startLine: number, endLine: number, pointerClientX?: number) => {
    const wrap = wrapRef.current;
    const surface = surfaceRef.current;
    const ta = taRef.current;
    if (!wrap || !surface || !ta) return null;
    const wrapRect = wrap.getBoundingClientRect();
    const cs = window.getComputedStyle(ta);
    const lineHeight = Number.parseFloat(cs.lineHeight) || 20;
    const padTop = Number.parseFloat(cs.paddingTop) || 12;
    const surfaceTop = surface.offsetTop;

    let top = surfaceTop + padTop + endLine * lineHeight - ta.scrollTop + 6;
    const maxTop = Math.max(surfaceTop + 8, wrapRect.height - 40);
    if (top > maxTop) {
      // Flip above selection if near the bottom edge.
      const above = surfaceTop + padTop + (startLine - 1) * lineHeight - ta.scrollTop - 36;
      top = above >= surfaceTop + 6 ? above : maxTop;
    }
    top = Math.max(surfaceTop + 6, Math.min(maxTop, top));

    let relX = 56;
    if (pointerClientX !== undefined) {
      relX = pointerClientX - wrapRect.left - 80;
      lastPointerXRef.current = relX;
    } else if (lastPointerXRef.current !== null) {
      relX = lastPointerXRef.current;
    }
    const maxLeft = Math.max(52, wrapRect.width - 220);
    const left = Math.max(52, Math.min(maxLeft, relX));
    return { top, left };
  };

  const applyScrollSync = (top: number, left: number) => {
    const lh = lineHeightRef.current;
    if (preRef.current) {
      preRef.current.scrollTop = top;
      preRef.current.scrollLeft = left;
    }
    if (gutterRef.current) {
      gutterRef.current.scrollTop = top;
    }
    if (flashElRef.current && flashLine) {
      flashElRef.current.style.top = `${12 + (flashLine.line - 1) * lh - top}px`;
    }
    if (hoverElRef.current && hoverLink) {
      hoverElRef.current.style.top = `${hoverLink.padTop + (hoverLink.line - 1) * hoverLink.lineHeight - top}px`;
      hoverElRef.current.style.left = `${hoverLink.padLeft + hoverLink.leftPx - left}px`;
    }
  };

  useLayoutEffect(() => {
    applyScrollSync(scrollPosRef.current.top, scrollPosRef.current.left);
    // Re-align native scroll offsets if virtual spacers or measured width changed.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [clampedStart, clampedEnd, contentMinWidth]);

  const scheduleSaveViewState = () => {
    if (!viewKey) return;
    if (saveTimerRef.current !== null) window.clearTimeout(saveTimerRef.current);
    saveTimerRef.current = window.setTimeout(() => {
      saveTimerRef.current = null;
      const el = taRef.current;
      if (!el) return;
      saveTabViewState(viewKey, {
        top: el.scrollTop,
        left: el.scrollLeft,
        selStart: el.selectionStart,
        selEnd: el.selectionEnd,
      });
    }, 150);
  };

  const syncScroll = () => {
    const ta = taRef.current;
    if (!ta) return;
    scrollPosRef.current = { top: ta.scrollTop, left: ta.scrollLeft };
    if (scrollRafRef.current !== null) return;
    scrollRafRef.current = window.requestAnimationFrame(() => {
      scrollRafRef.current = null;
      const el = taRef.current;
      if (!el) return;
      // Read scroll geometry before writing to avoid forced synchronous layout.
      const top = el.scrollTop;
      const left = el.scrollLeft;
      const vh = viewportHeightRef.current;
      scrollPosRef.current = { top, left };
      applyScrollSync(top, left);
      syncWindow(top, vh);
      scheduleSaveViewState();
      if (selection) {
        setPillPos(computePillPos(selection.startLine, selection.endLine));
      }
    });
  };

  const triggerGoto = (offset: number, pointerClientX?: number) => {
    if (!onGotoDefinition) return;
    if (pointerClientX !== undefined) lastPointerXRef.current = pointerClientX;
    const pos = lineColAt(value, offset);
    const symbol = extractWordAt(value, offset);
    const lineText = lineTextAt(value, pos.line);
    onGotoDefinition({ line: pos.line, col: pos.col, symbol, lineText });
  };

  const updateSelection = (pointerClientX?: number) => {
    const ta = taRef.current;
    if (!ta) return;
    const start = ta.selectionStart;
    const end = ta.selectionEnd;
    if (viewKey) {
      saveTabViewState(viewKey, { top: ta.scrollTop, left: ta.scrollLeft, selStart: start, selEnd: end });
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
    const ta = taRef.current;
    const q = findQuery;
    if (!ta || !q) return;
    const lower = value.toLowerCase();
    const needle = q.toLowerCase();
    const from = forward ? ta.selectionEnd : Math.max(0, ta.selectionStart - 1);
    let idx = forward ? lower.indexOf(needle, from) : lower.lastIndexOf(needle, from);
    if (idx === -1) {
      idx = forward ? lower.indexOf(needle) : lower.lastIndexOf(needle);
    }
    if (idx !== -1) {
      ta.focus();
      ta.setSelectionRange(idx, idx + q.length);
      const matchLine = lineColAt(value, idx).line;
      const lh = lineHeightRef.current;
      const targetTop = Math.max(0, 12 + (matchLine - 1) * lh - ta.clientHeight * 0.35);
      ta.scrollTop = targetTop;
      scrollPosRef.current = { top: targetTop, left: ta.scrollLeft };
      const vh = ta.clientHeight || viewportHeightRef.current;
      viewportHeightRef.current = vh;
      syncWindow(targetTop, vh, true);
      applyScrollSync(targetTop, ta.scrollLeft);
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

      <div ref={surfaceRef} className="wb-code-surface">
        <div ref={gutterRef} className="wb-code-gutter wb-code-gpu mono" aria-hidden="true">
          <div
            style={{
              paddingTop: clampedStart * lineHeightRef.current,
              paddingBottom: Math.max(0, lineCount - clampedEnd) * lineHeightRef.current + 48,
            }}
          >
            {gutterNumbers}
          </div>
        </div>
        <div className="wb-code-layers">
          {flashLine && (
            <div
              ref={flashElRef}
              key={flashLine.seq}
              className="wb-code-flash-line"
              aria-hidden="true"
              style={{
                top: 12 + (flashLine.line - 1) * lineHeightRef.current - scrollPosRef.current.top,
                height: lineHeightRef.current,
              }}
            />
          )}
          {hoverLink && (
            <span
              ref={hoverElRef}
              className="wb-code-link-underline"
              aria-hidden="true"
              style={{
                top: hoverLink.padTop + (hoverLink.line - 1) * hoverLink.lineHeight - scrollPosRef.current.top,
                left: hoverLink.padLeft + hoverLink.leftPx - scrollPosRef.current.left,
                width: hoverLink.widthPx,
                height: hoverLink.lineHeight,
              }}
            />
          )}
          <pre ref={preRef} className="wb-code-pre wb-code-gpu mono" aria-hidden="true">
            <code
              style={{
                display: "block",
                minWidth: contentMinWidth || undefined,
                paddingTop: clampedStart * lineHeightRef.current,
                paddingBottom: Math.max(0, lineCount - clampedEnd) * lineHeightRef.current + 48,
              }}
            >
              {renderedCode}
              {"\n"}
            </code>
          </pre>
          <textarea
            ref={taRef}
            {...NO_AUTOFILL_PROPS}
            className={`wb-code-ta mono ${cmdHeld && hoverLink ? "cmd-nav" : ""}`}
            value={value}
            readOnly={readOnly}
            spellCheck={false}
            autoCapitalize="off"
            autoCorrect="off"
            onScroll={syncScroll}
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
        const pos = computePillPos(definitions.anchorLine, definitions.anchorLine) ?? { top: 48, left: 56 };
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
