import { useEffect, useState, type RefObject } from "react";
import { library, type LibraryItemSummary } from "../../api";
import { CheckIcon, PinIcon, PlusIcon, SearchIcon, Spinner, XIcon } from "../../brand/Icons";
import { Popover } from "../../components/ui";
import { useT } from "../../i18n";
import { formatLibraryExcerpt } from "../../lib/libraryExcerpt";

interface Props {
  anchor: RefObject<HTMLElement | null>;
  open: boolean;
  activeId?: string | null;
  align?: "start" | "end";
  onClose: () => void;
  onSelect: (id: string) => void;
  onNewNote?: () => void;
}

/** Reusable quick search & open popover for Library items (shared by ChatHeader and embedded LibraryStage). */
export function LibraryQuickPicker({
  anchor,
  open,
  activeId = null,
  align = "end",
  onClose,
  onSelect,
  onNewNote,
}: Props) {
  const t = useT();
  const [query, setQuery] = useState("");
  const [items, setItems] = useState<LibraryItemSummary[]>([]);
  const [loading, setLoading] = useState(false);

  useEffect(() => {
    if (!open) {
      setQuery("");
      return;
    }
    const ctrl = new AbortController();
    const q = query.trim();
    const delay = q ? 140 : 0;
    setLoading(true);
    const timer = window.setTimeout(() => {
      const req = q
        ? library.searchItems({ q, limit: 25 }, ctrl.signal)
        : library.listItems({ limit: 25 }, ctrl.signal).then((p) => p.items);
      void req
        .then((rows) => {
          if (!ctrl.signal.aborted) setItems(rows);
        })
        .catch(() => {
          if (!ctrl.signal.aborted) setItems([]);
        })
        .finally(() => {
          if (!ctrl.signal.aborted) setLoading(false);
        });
    }, delay);
    return () => {
      window.clearTimeout(timer);
      ctrl.abort();
    };
  }, [open, query]);

  return (
    <Popover
      anchor={anchor}
      open={open}
      onClose={onClose}
      placement="bottom"
      align={align}
      className="menu-pop lib-quick-pop"
      role="dialog"
    >
      <div className="lib-quick-head">
        <div className="lib-search-box">
          <SearchIcon size={13} />
          <input
            autoFocus
            type="text"
            className="lib-search-input"
            placeholder={t("lib.searchPlaceholder")}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && items.length > 0) {
                e.preventDefault();
                onSelect(items[0].id);
                onClose();
              }
            }}
          />
          {query && (
            <button
              type="button"
              className="lib-search-clear"
              aria-label={t("common.close")}
              onClick={() => setQuery("")}
            >
              <XIcon size={12} />
            </button>
          )}
        </div>
      </div>

      <div className="lib-quick-list">
        {loading && items.length === 0 ? (
          <div className="lib-quick-empty">
            <Spinner size={14} />
          </div>
        ) : items.length === 0 ? (
          <div className="lib-quick-empty">{t("lib.emptyList")}</div>
        ) : (
          items.map((it) => {
            const active = it.id === activeId;
            const excerpt = formatLibraryExcerpt(it.kind, it.excerpt);
            return (
              <button
                key={it.id}
                type="button"
                className={`lib-quick-row ${active ? "active" : ""}`}
                onClick={() => {
                  onSelect(it.id);
                  onClose();
                }}
              >
                <span className="lib-quick-row-main">
                  <span className="lib-quick-row-title">
                    {it.pinned && <PinIcon size={11} />}
                    <span>{it.title}</span>
                  </span>
                  <span className="lib-quick-row-sub">
                    {it.kind !== "markdown" && <span className="lib-item-kind">{it.kind.toUpperCase()}</span>}
                    {it.kind !== "markdown" && <span className="lib-meta-sep">·</span>}
                    <span>{it.notebook_name} / {it.section_name}</span>
                    {excerpt && (
                      <>
                        <span className="lib-meta-sep">·</span>
                        <span>{excerpt}</span>
                      </>
                    )}
                  </span>
                </span>
                {active && <CheckIcon size={13} />}
              </button>
            );
          })
        )}
      </div>

      {onNewNote && (
        <>
          <div className="lib-ctx-divider" />
          <div className="menu-list">
            <button
              type="button"
              className="menu-item"
              onClick={() => {
                onClose();
                onNewNote();
              }}
            >
              <span className="menu-item-icon"><PlusIcon size={14} /></span>
              <span className="menu-item-label">{t("lib.newNote")}</span>
            </button>
          </div>
        </>
      )}
    </Popover>
  );
}
