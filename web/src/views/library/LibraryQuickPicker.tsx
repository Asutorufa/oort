import { useEffect, useState, type RefObject } from "react";
import { CheckIcon, PinIcon, PlusIcon, SearchIcon, Spinner } from "../../brand/Icons";
import { Popover } from "../../components/ui";
import { useT } from "../../i18n";
import { formatLibraryExcerpt } from "../../lib/libraryExcerpt";
import { SearchClear } from "./SearchClear";
import { useLibrarySearch } from "./useLibrarySearch";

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
  const items = useLibrarySearch(query, { limit: 25, delay: 140, enabled: open });

  useEffect(() => {
    if (!open) setQuery("");
  }, [open]);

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
              if (e.key === "Enter" && items?.length) {
                e.preventDefault();
                onSelect(items[0].id);
                onClose();
              }
            }}
          />
          <SearchClear shown={query !== ""} onClear={() => setQuery("")} />
        </div>
      </div>

      <div className="lib-quick-list">
        {!items ? (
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
