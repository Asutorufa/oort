import { forwardRef, useEffect, useImperativeHandle, useMemo, useRef, useState, type ReactNode } from "react";
import { useT } from "../../../i18n";
import { languageFor, type HastNode } from "../../attachments/codeLines";

export interface EditorSelectionRange {
  startLine: number;
  endLine: number;
  text: string;
}

export interface CodeEditorHandle {
  openSearch: () => void;
  focus: () => void;
}

interface CodeEditorProps {
  path: string;
  value: string;
  readOnly?: boolean;
  onChange?: (next: string) => void;
  onSave?: () => void;
  onCursorChange?: (pos: { line: number; col: number }) => void;
  onQuoteSelection?: (sel: EditorSelectionRange) => void;
}

type HighlightFn = (source: string, language: string) => HastNode[] | null;
let highlightCache: HighlightFn | null = null;
let highlightPromise: Promise<HighlightFn> | null = null;
function loadHighlight(): Promise<HighlightFn> {
  if (highlightCache) return Promise.resolve(highlightCache);
  if (!highlightPromise) {
    highlightPromise = import("../../attachments/highlight").then((m) => {
      highlightCache = m.highlight;
      return m.highlight;
    });
  }
  return highlightPromise;
}

const renderHast = (node: HastNode, key: number): ReactNode =>
  node.type === "text" ? (
    node.value
  ) : (
    <span key={key} className={node.properties?.className?.join(" ")}>
      {node.children.map(renderHast)}
    </span>
  );

function lineColAt(text: string, offset: number): { line: number; col: number } {
  const before = text.slice(0, offset);
  const lines = before.split("\n");
  return { line: lines.length, col: lines[lines.length - 1].length + 1 };
}

export const CodeEditor = forwardRef<CodeEditorHandle, CodeEditorProps>(function CodeEditor(
  { path, value, readOnly = false, onChange, onSave, onCursorChange, onQuoteSelection },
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

  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState("");
  const [replaceText, setReplaceText] = useState("");
  const [selection, setSelection] = useState<EditorSelectionRange | null>(null);
  const [pillPos, setPillPos] = useState<{ top: number; left: number } | null>(null);
  const [highlighter, setHighlighter] = useState<HighlightFn | null>(() => highlightCache);

  const language = languageFor(path);
  useEffect(() => {
    if (!language || highlighter) return;
    let active = true;
    void loadHighlight().then(
      (fn) => {
        if (active) setHighlighter(() => fn);
      },
      () => {},
    );
    return () => {
      active = false;
    };
  }, [language, highlighter]);

  useImperativeHandle(ref, () => ({
    openSearch: () => {
      setFindOpen(true);
      requestAnimationFrame(() => findInputRef.current?.focus());
    },
    focus: () => taRef.current?.focus(),
  }));

  const lineCount = useMemo(() => value.split("\n").length, [value]);
  const highlighted = useMemo(() => {
    if (!language || !highlighter || value.length > 120_000) return null;
    return highlighter(value, language);
  }, [value, language, highlighter]);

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

  const syncScroll = () => {
    const ta = taRef.current;
    if (!ta) return;
    if (preRef.current) {
      preRef.current.scrollTop = ta.scrollTop;
      preRef.current.scrollLeft = ta.scrollLeft;
    }
    if (gutterRef.current) {
      gutterRef.current.scrollTop = ta.scrollTop;
    }
    if (selection) {
      setPillPos(computePillPos(selection.startLine, selection.endLine));
    }
  };

  const updateSelection = (pointerClientX?: number) => {
    const ta = taRef.current;
    if (!ta) return;
    const start = ta.selectionStart;
    const end = ta.selectionEnd;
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
        <div ref={gutterRef} className="wb-code-gutter mono" aria-hidden="true">
          {Array.from({ length: lineCount }, (_, i) => (
            <div key={i} className="wb-code-ln">
              {i + 1}
            </div>
          ))}
        </div>
        <div className="wb-code-layers">
          <pre ref={preRef} className="wb-code-pre mono" aria-hidden="true">
            <code>{highlighted ? highlighted.map(renderHast) : value}</code>
            {"\n"}
          </pre>
          <textarea
            ref={taRef}
            className="wb-code-ta mono"
            value={value}
            readOnly={readOnly}
            spellCheck={false}
            autoCapitalize="off"
            autoCorrect="off"
            onScroll={syncScroll}
            onChange={(e) => onChange?.(e.target.value)}
            onSelect={() => updateSelection()}
            onKeyUp={() => updateSelection()}
            onMouseUp={(e) => updateSelection(e.clientX)}
            onKeyDown={(e) => {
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

      {selection && pillPos && onQuoteSelection && (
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
    </div>
  );
});
