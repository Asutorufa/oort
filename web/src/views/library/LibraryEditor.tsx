import { AnimatePresence } from "motion/react";
import { useCallback, useMemo, useRef, useState, type KeyboardEvent, type RefObject } from "react";
import type { LibraryItemSummary, LibraryKind } from "../../api";
import {
  CodeEditor,
  type CodeEditorHandle,
  type EditorSelectionRange,
} from "../../components/workspace/workbench/CodeEditor";
import { offsetForLineCol } from "../../components/workspace/workbench/codeNav";
import { useT } from "../../i18n";
import { buildLibraryMarkdownLink, detectWikiLinkTrigger } from "../../lib/libraryLinks";
import { LibraryWikiSuggest } from "./LibraryWikiSuggest";

interface Props {
  editorRef: RefObject<CodeEditorHandle | null>;
  itemId: string;
  kind: LibraryKind;
  path: string;
  value: string;
  onChange: (next: string) => void;
  onSave: () => void;
  onQuoteSelection?: (sel: EditorSelectionRange) => void;
  onSuggestSelection?: (sel: EditorSelectionRange) => void;
  onCopyLinkSelection?: (sel: EditorSelectionRange) => void;
}

/**
 * Wraps `CodeEditor` for Library items, adding `[[` reference autocomplete in Markdown documents
 * and floating selection actions (Suggest edit, Quote, Copy link) reusing `.selection-pop`.
 */
export function LibraryEditor({
  editorRef,
  itemId,
  kind,
  path,
  value,
  onChange,
  onSave,
  onQuoteSelection,
  onSuggestSelection,
  onCopyLinkSelection,
}: Props) {
  const t = useT();
  const [cursor, setCursor] = useState<{ line: number; col: number } | null>(null);
  const [dismissedAt, setDismissedAt] = useState<number | null>(null);
  const [activeIndex, setActiveIndex] = useState(0);
  const itemsRef = useRef<LibraryItemSummary[]>([]);

  const cursorOffset = useMemo(
    () => (cursor ? offsetForLineCol(value, cursor.line, cursor.col) : null),
    [value, cursor],
  );

  const trigger = useMemo(() => {
    if (kind !== "markdown" || cursorOffset === null) return null;
    const hit = detectWikiLinkTrigger(value, cursorOffset);
    if (!hit || hit.startOffset === dismissedAt) return null;
    return hit;
  }, [kind, value, cursorOffset, dismissedAt]);

  const handleItemsChange = useCallback((rows: LibraryItemSummary[]) => {
    itemsRef.current = rows;
    setActiveIndex(0);
  }, []);

  const pickItem = useCallback(
    (target: LibraryItemSummary) => {
      if (!trigger || cursorOffset === null) return;
      const link = buildLibraryMarkdownLink(target.title, target.id);
      const next = `${value.slice(0, trigger.startOffset)}${link}${value.slice(cursorOffset)}`;
      const nextOffset = trigger.startOffset + link.length;
      setDismissedAt(null);
      onChange(next);
      window.requestAnimationFrame(() => editorRef.current?.setCursorOffset(nextOffset));
    },
    [trigger, cursorOffset, value, onChange, editorRef],
  );

  const handleKeyDown = useCallback(
    (e: KeyboardEvent<HTMLTextAreaElement>) => {
      if (!trigger) return;
      const list = itemsRef.current;
      if (e.key === "Escape") {
        e.preventDefault();
        setDismissedAt(trigger.startOffset);
        return;
      }
      if (list.length === 0) return;
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setActiveIndex((i) => (i + 1) % list.length);
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        setActiveIndex((i) => (i - 1 + list.length) % list.length);
      } else if (e.key === "Enter" || e.key === "Tab") {
        e.preventDefault();
        const chosen = list[Math.min(activeIndex, list.length - 1)];
        if (chosen) pickItem(chosen);
      }
    },
    [trigger, activeIndex, pickItem],
  );

  const hasSelectionActions = Boolean(onSuggestSelection || onQuoteSelection || onCopyLinkSelection);

  return (
    <div className="lib-editor-wrap">
      <CodeEditor
        ref={editorRef}
        viewKey={`library:${itemId}`}
        path={path}
        value={value}
        onChange={(next) => {
          setDismissedAt(null);
          onChange(next);
        }}
        onCursorChange={setCursor}
        onKeyDown={handleKeyDown}
        onSave={onSave}
        renderSelectionBar={
          hasSelectionActions
            ? (sel, _rangeLabel, clear) => (
                <div className="selection-pop" role="toolbar" aria-label={t("quote.actions")}>
                  {onSuggestSelection && (
                    <button
                      type="button"
                      className="primary-action"
                      onClick={() => {
                        clear();
                        onSuggestSelection(sel);
                      }}
                    >
                      {t("canvas.suggestEdit")}
                    </button>
                  )}
                  {onQuoteSelection && (
                    <button
                      type="button"
                      onClick={() => {
                        clear();
                        onQuoteSelection(sel);
                      }}
                    >
                      {t("quote.quote")}
                    </button>
                  )}
                  {onCopyLinkSelection && (
                    <button
                      type="button"
                      onClick={() => {
                        clear();
                        onCopyLinkSelection(sel);
                      }}
                    >
                      {t("lib.copySectionLink")}
                    </button>
                  )}
                </div>
              )
            : undefined
        }
      />
      <AnimatePresence>
        {trigger && (
          <LibraryWikiSuggest
            key="suggest"
            query={trigger.query}
            activeIndex={activeIndex}
            excludeId={itemId}
            onItemsChange={handleItemsChange}
            onPick={pickItem}
            onHoverIndex={setActiveIndex}
          />
        )}
      </AnimatePresence>
    </div>
  );
}
