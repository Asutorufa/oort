import { useEffect, useState } from "react";
import { library, type LibraryItemSummary } from "../../api";
import { PinIcon, Spinner } from "../../brand/Icons";
import { useT } from "../../i18n";

interface Props {
  query: string;
  activeIndex: number;
  excludeId?: string;
  onItemsChange: (items: LibraryItemSummary[]) => void;
  onPick: (item: LibraryItemSummary) => void;
  onHoverIndex: (idx: number) => void;
}

/**
 * Floating `[[` reference autocomplete inside the Library Markdown editor.
 * Inserts a standard Markdown `[Title](library:<id>)` link when an item is chosen.
 */
export function LibraryWikiSuggest({
  query,
  activeIndex,
  excludeId,
  onItemsChange,
  onPick,
  onHoverIndex,
}: Props) {
  const t = useT();
  const [items, setItems] = useState<LibraryItemSummary[]>([]);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    const ctrl = new AbortController();
    const q = query.trim();
    const delay = q ? 100 : 0;
    setLoading(true);
    const timer = window.setTimeout(() => {
      const req = q
        ? library.searchItems({ q, limit: 12 }, ctrl.signal)
        : library.listItems({ limit: 12 }, ctrl.signal).then((p) => p.items);
      void req
        .then((rows) => {
          if (ctrl.signal.aborted) return;
          const filtered = excludeId ? rows.filter((r) => r.id !== excludeId) : rows;
          setItems(filtered);
          onItemsChange(filtered);
        })
        .catch(() => {
          if (ctrl.signal.aborted) return;
          setItems([]);
          onItemsChange([]);
        })
        .finally(() => {
          if (!ctrl.signal.aborted) setLoading(false);
        });
    }, delay);
    return () => {
      window.clearTimeout(timer);
      ctrl.abort();
    };
  }, [query, excludeId, onItemsChange]);

  return (
    <div
      className="menu-pop lib-wiki-suggest"
      role="listbox"
      aria-label={t("lib.insertLink")}
      onMouseDown={(e) => e.preventDefault()}
    >
      {loading && items.length === 0 ? (
        <div className="lib-quick-empty">
          <Spinner size={13} />
        </div>
      ) : items.length === 0 ? (
        <div className="lib-quick-empty">{t("lib.emptyList")}</div>
      ) : (
        items.map((it, idx) => (
          <button
            key={it.id}
            type="button"
            role="option"
            aria-selected={idx === activeIndex}
            className={`lib-quick-row ${idx === activeIndex ? "active" : ""}`}
            onMouseEnter={() => onHoverIndex(idx)}
            onClick={() => onPick(it)}
          >
            <span className="lib-quick-row-main">
              <span className="lib-quick-row-title">
                {it.pinned && <PinIcon size={11} />}
                <span>{it.title}</span>
              </span>
              <span className="lib-quick-row-sub">
                {it.notebook_name} / {it.section_name}
              </span>
            </span>
          </button>
        ))
      )}
    </div>
  );
}
