import { useMemo, useRef, useState } from "react";
import type { LibraryItemSummary, LibraryKind, RecentCanvasEntry } from "../../api";
import { PinIcon, PlusIcon } from "../../brand/Icons";
import { useT } from "../../i18n";

const KINDS: { id: LibraryKind | ""; label: "lib.kind.all" | "lib.kind.markdown" | "lib.kind.html" | "lib.kind.svg" | "lib.kind.mermaid" }[] = [
  { id: "", label: "lib.kind.all" },
  { id: "markdown", label: "lib.kind.markdown" },
  { id: "html", label: "lib.kind.html" },
  { id: "mermaid", label: "lib.kind.mermaid" },
  { id: "svg", label: "lib.kind.svg" },
];

const ROW_HEIGHT = 74;
const OVERSCAN = 8;

interface Props {
  isRecentMode: boolean;
  items: LibraryItemSummary[];
  recentCanvases: RecentCanvasEntry[];
  selectedId: string | null;
  search: string;
  kindFilter: LibraryKind | "";
  loading: boolean;
  hasMore: boolean;
  onSearchChange: (q: string) => void;
  onKindChange: (kind: LibraryKind | "") => void;
  onSelectItem: (id: string) => void;
  onNewNote: () => void;
  onLoadMore: () => void;
  onPromoteRecent: (entry: RecentCanvasEntry) => void;
  onOpenLibraryItem: (id: string) => void;
}

/** Order items so 1-level sub-pages appear right below their parent when both are loaded. */
function orderWithSubpages(items: LibraryItemSummary[]): LibraryItemSummary[] {
  const byId = new Set(items.map((i) => i.id));
  const childrenByParent = new Map<string, LibraryItemSummary[]>();
  const roots: LibraryItemSummary[] = [];
  for (const item of items) {
    if (item.parent_id && byId.has(item.parent_id)) {
      const list = childrenByParent.get(item.parent_id) ?? [];
      list.push(item);
      childrenByParent.set(item.parent_id, list);
    } else {
      roots.push(item);
    }
  }
  const out: LibraryItemSummary[] = [];
  for (const root of roots) {
    out.push(root);
    const kids = childrenByParent.get(root.id);
    if (kids) out.push(...kids);
  }
  return out;
}

function formatDate(ts: number): string {
  try {
    return new Date(ts * 1000).toLocaleDateString(undefined, { month: "short", day: "numeric" });
  } catch {
    return "";
  }
}

export function LibraryList({
  isRecentMode,
  items,
  recentCanvases,
  selectedId,
  search,
  kindFilter,
  loading,
  hasMore,
  onSearchChange,
  onKindChange,
  onSelectItem,
  onNewNote,
  onLoadMore,
  onPromoteRecent,
  onOpenLibraryItem,
}: Props) {
  const t = useT();
  const scrollRef = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportH, setViewportH] = useState(640);

  const ordered = useMemo(() => orderWithSubpages(items), [items]);
  const useVirtual = ordered.length > 80;
  const startIdx = useVirtual ? Math.max(0, Math.floor(scrollTop / ROW_HEIGHT) - OVERSCAN) : 0;
  const endIdx = useVirtual
    ? Math.min(ordered.length, Math.ceil((scrollTop + viewportH) / ROW_HEIGHT) + OVERSCAN)
    : ordered.length;
  const visible = ordered.slice(startIdx, endIdx);

  return (
    <section className="lib-list-pane" aria-label={t("lib.title")}>
      <div className="lib-list-head">
        <div className="lib-search-row">
          {!isRecentMode && (
            <input
              type="search"
              className="lib-search-input"
              placeholder={t("lib.searchPlaceholder")}
              value={search}
              onChange={(e) => onSearchChange(e.target.value)}
            />
          )}
          <button
            type="button"
            className="btn primary sm"
            title={t("lib.newNote")}
            onClick={onNewNote}
          >
            <PlusIcon size={13} />
            <span>{t("lib.newNote")}</span>
          </button>
        </div>

        {!isRecentMode && (
          <div className="lib-kind-pills">
            {KINDS.map((k) => (
              <button
                key={k.id || "all"}
                type="button"
                className={`lib-kind-pill ${kindFilter === k.id ? "active" : ""}`}
                onClick={() => onKindChange(k.id)}
              >
                {t(k.label)}
              </button>
            ))}
          </div>
        )}
      </div>

      <div
        ref={scrollRef}
        className="lib-list-scroll"
        onScroll={(e) => {
          const el = e.currentTarget;
          setScrollTop(el.scrollTop);
          if (el.clientHeight !== viewportH) setViewportH(el.clientHeight);
        }}
      >
        {isRecentMode ? (
          recentCanvases.length === 0 ? (
            <div className="lib-empty">{t("lib.emptyRecent")}</div>
          ) : (
            recentCanvases.map((entry) => (
              <div key={`${entry.session_id}:${entry.canvas_id}`} className="lib-recent-card">
                <div className="lib-recent-info">
                  <div className="lib-recent-title">
                    <span className="lib-kind-badge" style={{ marginRight: 6 }}>
                      {entry.kind}
                    </span>
                    {entry.title}
                  </div>
                  <div className="lib-recent-sub">
                    {entry.session_title || entry.session_id} · v{entry.latest_version} · {formatDate(entry.updated_at)}
                  </div>
                </div>
                {entry.library_item_id ? (
                  <button
                    type="button"
                    className="btn ghost sm"
                    onClick={() => onOpenLibraryItem(entry.library_item_id!)}
                  >
                    {t("lib.openInLibrary")}
                  </button>
                ) : (
                  <button
                    type="button"
                    className="btn primary sm"
                    onClick={() => onPromoteRecent(entry)}
                  >
                    {t("lib.promote")}
                  </button>
                )}
              </div>
            ))
          )
        ) : ordered.length === 0 && !loading ? (
          <div className="lib-empty">
            <span>{t("lib.emptyList")}</span>
            <button type="button" className="btn primary sm" onClick={onNewNote}>
              <PlusIcon size={13} />
              <span>{t("lib.newNote")}</span>
            </button>
          </div>
        ) : (
          <div style={useVirtual ? { position: "relative", height: ordered.length * ROW_HEIGHT } : undefined}>
            <div style={useVirtual ? { transform: `translateY(${startIdx * ROW_HEIGHT}px)` } : undefined}>
              {visible.map((item) => {
                const active = item.id === selectedId;
                return (
                  <button
                    key={item.id}
                    type="button"
                    className={`lib-item-row ${active ? "active" : ""} ${item.parent_id ? "subpage" : ""}`}
                    style={useVirtual ? { height: ROW_HEIGHT - 2 } : undefined}
                    onClick={() => onSelectItem(item.id)}
                  >
                    <div className="lib-item-top">
                      {item.pinned && <PinIcon size={11} />}
                      <span className="lib-item-title">{item.title}</span>
                      <span className="lib-kind-badge">{item.kind === "markdown" ? "md" : item.kind}</span>
                    </div>
                    {item.excerpt && <div className="lib-item-excerpt">{item.excerpt}</div>}
                    <div className="lib-item-meta">
                      <span>
                        {item.notebook_name} / {item.section_name}
                      </span>
                      <span>·</span>
                      <span>v{item.current_version}</span>
                      <span>·</span>
                      <span>{formatDate(item.updated_at)}</span>
                    </div>
                  </button>
                );
              })}
            </div>
            {hasMore && !search.trim() && (
              <button
                type="button"
                className="btn ghost sm lib-load-more"
                disabled={loading}
                onClick={onLoadMore}
              >
                {t("lib.loadMore")}
              </button>
            )}
          </div>
        )}
      </div>
    </section>
  );
}
