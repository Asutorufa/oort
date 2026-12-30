import { motion } from "motion/react";
import { useEffect, useMemo } from "react";
import type { LibraryItemSummary } from "../../api";
import { PinIcon, Spinner } from "../../brand/Icons";
import { useT } from "../../i18n";
import { popover } from "../../lib/motion";
import { useLibrarySearch } from "./useLibrarySearch";

interface Props {
  query: string;
  activeIndex: number;
  excludeId?: string;
  onItemsChange: (items: LibraryItemSummary[]) => void;
  onPick: (item: LibraryItemSummary) => void;
  onHoverIndex: (idx: number) => void;
}

/**
 * Floating `[[` reference autocomplete inside the Library Markdown editor, in an `AnimatePresence`.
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
  const found = useLibrarySearch(query, { limit: 12, delay: 100 });
  const items = useMemo(() => found?.filter((r) => r.id !== excludeId) ?? null, [found, excludeId]);

  useEffect(() => {
    onItemsChange(items ?? []);
  }, [items, onItemsChange]);

  return (
    <motion.div
      className="menu-pop lib-wiki-suggest"
      role="listbox"
      aria-label={t("lib.insertLink")}
      variants={popover("bottom")}
      initial="hidden"
      animate="shown"
      exit="exit"
      onMouseDown={(e) => e.preventDefault()}
    >
      {!items ? (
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
    </motion.div>
  );
}
