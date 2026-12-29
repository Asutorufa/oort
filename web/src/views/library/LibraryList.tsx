import { useEffect, useMemo, useRef, useState } from "react";
import type { LibraryItemSummary, LibraryKind, LibraryTree, RecentCanvasEntry } from "../../api";
import { ArrowLeftIcon, ChevronRightIcon, FolderIcon, PinIcon, PlusIcon, TrashIcon } from "../../brand/Icons";
import { ConfirmModal } from "../../components/common";
import { useT } from "../../i18n";
import { DRAG_MIME } from "./LibraryNav";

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
  tree: LibraryTree | null;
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
  onMoveItems: (itemIds: string[], sectionId: string, sectionLabel: string) => void;
  onDeleteItems: (itemIds: string[]) => void;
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
  tree,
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
  onMoveItems,
  onDeleteItems,
}: Props) {
  const t = useT();
  const scrollRef = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportH, setViewportH] = useState(640);
  const [checkedIds, setCheckedIds] = useState<string[]>([]);
  const [lastAnchorId, setLastAnchorId] = useState<string | null>(null);
  const [ctxMenu, setCtxMenu] = useState<{
    x: number;
    y: number;
    targetIds: string[];
    page: "main" | "notebooks" | "sections";
    notebookId?: string;
  } | null>(null);
  const [batchMoveOpen, setBatchMoveOpen] = useState(false);
  const [batchMoveNotebookId, setBatchMoveNotebookId] = useState<string | null>(null);
  const [confirmBatchDelete, setConfirmBatchDelete] = useState<string[] | null>(null);

  const ordered = useMemo(() => orderWithSubpages(items), [items]);
  const checkedSet = useMemo(() => new Set(checkedIds), [checkedIds]);
  const notebooks = tree?.notebooks ?? [];
  const ctxNotebook = ctxMenu?.notebookId
    ? (notebooks.find((n) => n.id === ctxMenu.notebookId) ?? null)
    : null;
  const batchNotebook = batchMoveNotebookId
    ? (notebooks.find((n) => n.id === batchMoveNotebookId) ?? null)
    : null;

  // Close context menu on outside click or Escape.
  useEffect(() => {
    if (!ctxMenu) return;
    const close = () => setCtxMenu(null);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("click", close);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("keydown", onKey);
    };
  }, [ctxMenu]);

  // Clear stale checked ids when items list changes.
  useEffect(() => {
    const valid = new Set(items.map((i) => i.id));
    setCheckedIds((prev) => {
      const next = prev.filter((id) => valid.has(id));
      return next.length === prev.length ? prev : next;
    });
  }, [items]);

  const handleRowClick = (e: React.MouseEvent, item: LibraryItemSummary) => {
    if (e.shiftKey && lastAnchorId) {
      e.preventDefault();
      const a = ordered.findIndex((x) => x.id === lastAnchorId);
      const b = ordered.findIndex((x) => x.id === item.id);
      if (a >= 0 && b >= 0) {
        const [lo, hi] = a < b ? [a, b] : [b, a];
        const range = ordered.slice(lo, hi + 1).map((x) => x.id);
        setCheckedIds((prev) => Array.from(new Set([...prev, ...range])));
        return;
      }
    }
    if (e.metaKey || e.ctrlKey) {
      e.preventDefault();
      setCheckedIds((prev) =>
        prev.includes(item.id) ? prev.filter((id) => id !== item.id) : [...prev, item.id],
      );
      setLastAnchorId(item.id);
      return;
    }
    setCheckedIds([]);
    setLastAnchorId(item.id);
    onSelectItem(item.id);
  };

  const handleRowContextMenu = (e: React.MouseEvent, item: LibraryItemSummary) => {
    e.preventDefault();
    const targetIds = checkedSet.has(item.id) ? checkedIds : [item.id];
    const x = Math.min(e.clientX, window.innerWidth - 230);
    const y = Math.min(e.clientY, window.innerHeight - 260);
    setCtxMenu({ x: Math.max(8, x), y: Math.max(8, y), targetIds, page: "main" });
  };

  const handleDragStart = (e: React.DragEvent, item: LibraryItemSummary) => {
    const dragIds = checkedSet.has(item.id) ? checkedIds : [item.id];
    e.dataTransfer.setData(DRAG_MIME, JSON.stringify(dragIds));
    e.dataTransfer.effectAllowed = "move";
  };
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

        {!isRecentMode && checkedIds.length > 0 && (
          <div className="lib-batch-bar">
            <span className="lib-batch-count">{t("lib.selectedCount", { count: checkedIds.length })}</span>
            <div className="lib-batch-actions">
              <button
                type="button"
                className="btn ghost xs"
                onClick={() => setBatchMoveOpen((o) => !o)}
              >
                <FolderIcon size={12} />
                <span>{t("lib.moveTo")}</span>
              </button>
              <button
                type="button"
                className="btn ghost xs"
                onClick={() => setConfirmBatchDelete(checkedIds)}
              >
                <TrashIcon size={12} />
              </button>
              <button
                type="button"
                className="btn ghost xs"
                onClick={() => {
                  setCheckedIds([]);
                  setBatchMoveOpen(false);
                }}
              >
                {t("lib.clearSelection")}
              </button>
            </div>
          </div>
        )}

        {batchMoveOpen && checkedIds.length > 0 && (
          <div className="lib-batch-move-list">
            {batchNotebook ? (
              <>
                <button
                  type="button"
                  className="lib-ctx-item lib-ver-back"
                  onClick={() => setBatchMoveNotebookId(null)}
                >
                  <ArrowLeftIcon size={12} />
                  <span>{batchNotebook.name}</span>
                </button>
                <div className="lib-ctx-divider" />
                {batchNotebook.sections.map((sec) => (
                  <button
                    key={sec.id}
                    type="button"
                    className="lib-ctx-item"
                    onClick={() => {
                      onMoveItems(checkedIds, sec.id, `${batchNotebook.name} / ${sec.name}`);
                      setCheckedIds([]);
                      setBatchMoveOpen(false);
                      setBatchMoveNotebookId(null);
                    }}
                  >
                    <span className="lib-sec-dot" style={{ background: sec.color || batchNotebook.color || "var(--accent)" }} />
                    <span>{sec.name}</span>
                  </button>
                ))}
              </>
            ) : (
              notebooks.map((nb) => (
                <button
                  key={nb.id}
                  type="button"
                  className="lib-ctx-item"
                  onClick={() => {
                    if (nb.sections.length === 1) {
                      const only = nb.sections[0];
                      onMoveItems(checkedIds, only.id, nb.is_inbox ? nb.name : `${nb.name} / ${only.name}`);
                      setCheckedIds([]);
                      setBatchMoveOpen(false);
                      setBatchMoveNotebookId(null);
                    } else {
                      setBatchMoveNotebookId(nb.id);
                    }
                  }}
                >
                  <span className="lib-sec-dot" style={{ background: nb.color || "var(--accent)" }} />
                  <span style={{ flex: 1 }}>{nb.name}</span>
                  {nb.sections.length > 1 && <ChevronRightIcon size={12} />}
                </button>
              ))
            )}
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
                const checked = checkedSet.has(item.id);
                return (
                  <button
                    key={item.id}
                    type="button"
                    draggable
                    className={`lib-item-row ${active ? "active" : ""} ${checked ? "multi-selected" : ""} ${item.parent_id ? "subpage" : ""}`}
                    style={useVirtual ? { height: ROW_HEIGHT - 2 } : undefined}
                    onClick={(e) => handleRowClick(e, item)}
                    onContextMenu={(e) => handleRowContextMenu(e, item)}
                    onDragStart={(e) => handleDragStart(e, item)}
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

      {ctxMenu && (
        <div
          className="menu-pop lib-ctx-menu"
          style={{ left: ctxMenu.x, top: ctxMenu.y }}
          role="menu"
          onClick={(e) => e.stopPropagation()}
        >
          {ctxMenu.page === "main" ? (
            <div className="menu-list">
              <button
                type="button"
                role="menuitem"
                className="menu-item"
                onClick={() => setCtxMenu((prev) => (prev ? { ...prev, page: "notebooks", notebookId: undefined } : null))}
              >
                <span className="menu-item-icon"><FolderIcon size={14} /></span>
                <span className="menu-item-label">
                  {t("lib.moveTo")}
                  {ctxMenu.targetIds.length > 1 ? ` (${ctxMenu.targetIds.length})` : ""}
                </span>
                <ChevronRightIcon size={13} />
              </button>
              <div className="lib-ctx-divider" />
              <button
                type="button"
                role="menuitem"
                className="menu-item danger-item"
                onClick={() => {
                  const ids = ctxMenu.targetIds;
                  setCtxMenu(null);
                  setConfirmBatchDelete(ids);
                }}
              >
                <span className="menu-item-icon"><TrashIcon size={14} /></span>
                <span className="menu-item-label">
                  {ctxMenu.targetIds.length > 1
                    ? t("lib.deleteSelected", { count: ctxMenu.targetIds.length })
                    : t("lib.deleteItem")}
                </span>
              </button>
            </div>
          ) : ctxMenu.page === "notebooks" ? (
            <div className="menu-list">
              <button
                type="button"
                role="menuitem"
                className="menu-item lib-ver-back"
                onClick={() => setCtxMenu((prev) => (prev ? { ...prev, page: "main", notebookId: undefined } : null))}
              >
                <span className="menu-item-icon"><ArrowLeftIcon size={13} /></span>
                <span className="menu-item-label">{t("lib.moveTo")}</span>
              </button>
              <div className="lib-ctx-divider" />
              <div className="lib-ctx-sections">
                {notebooks.map((nb) => (
                  <button
                    key={nb.id}
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      if (nb.sections.length === 1) {
                        const only = nb.sections[0];
                        onMoveItems(
                          ctxMenu.targetIds,
                          only.id,
                          nb.is_inbox ? nb.name : `${nb.name} / ${only.name}`,
                        );
                        setCheckedIds([]);
                        setCtxMenu(null);
                      } else {
                        setCtxMenu((prev) =>
                          prev ? { ...prev, page: "sections", notebookId: nb.id } : null,
                        );
                      }
                    }}
                  >
                    <span className="lib-sec-dot" style={{ background: nb.color || "var(--accent)" }} />
                    <span className="menu-item-label">{nb.name}</span>
                    {nb.sections.length > 1 && <ChevronRightIcon size={13} />}
                  </button>
                ))}
              </div>
            </div>
          ) : (
            <div className="menu-list">
              <button
                type="button"
                role="menuitem"
                className="menu-item lib-ver-back"
                onClick={() => setCtxMenu((prev) => (prev ? { ...prev, page: "notebooks", notebookId: undefined } : null))}
              >
                <span className="menu-item-icon"><ArrowLeftIcon size={13} /></span>
                <span className="menu-item-label">{ctxNotebook?.name ?? t("lib.notebooks")}</span>
              </button>
              <div className="lib-ctx-divider" />
              <div className="lib-ctx-sections">
                {(ctxNotebook?.sections ?? []).map((sec) => (
                  <button
                    key={sec.id}
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      onMoveItems(
                        ctxMenu.targetIds,
                        sec.id,
                        `${ctxNotebook?.name ?? ""} / ${sec.name}`,
                      );
                      setCheckedIds([]);
                      setCtxMenu(null);
                    }}
                  >
                    <span
                      className="lib-sec-dot"
                      style={{ background: sec.color || ctxNotebook?.color || "var(--accent)" }}
                    />
                    <span className="menu-item-label">{sec.name}</span>
                  </button>
                ))}
              </div>
            </div>
          )}
        </div>
      )}

      {confirmBatchDelete && (
        <ConfirmModal
          title={t("lib.deleteItem")}
          body={t("lib.deleteSelectedConfirm", { count: confirmBatchDelete.length })}
          confirmLabel={t("common.delete")}
          cancelLabel={t("common.cancel")}
          danger
          onConfirm={() => {
            const ids = confirmBatchDelete;
            setConfirmBatchDelete(null);
            setCheckedIds([]);
            onDeleteItems(ids);
          }}
          onClose={() => setConfirmBatchDelete(null)}
        />
      )}
    </section>
  );
}
