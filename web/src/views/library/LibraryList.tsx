import { AnimatePresence, LayoutGroup, motion, useReducedMotion } from "motion/react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { createPortal } from "react-dom";
import type { LibraryItemSummary, LibraryKind, LibraryTree, RecentCanvasEntry } from "../../api";
import {
  ChevronDown,
  ChevronRightIcon,
  FolderIcon,
  MenuIcon,
  PinIcon,
  PlusIcon,
  SearchIcon,
  TrashIcon,
  XIcon,
} from "../../brand/Icons";
import { ConfirmModal } from "../../components/common";
import { Collapse, Fold, Popover, Rolling, SlideSwap } from "../../components/ui";
import { useContextMenu } from "../../components/workspace/workbench/useContextMenu";
import { useT } from "../../i18n";
import { formatLibraryExcerpt } from "../../lib/libraryExcerpt";
import { fade, fadeSlow, glide, grow, spring } from "../../lib/motion";
import { paneSliding } from "../../lib/paneSlide";
import { useScopeLook } from "../../theme/ThemeProvider";
import type { LibraryScope } from "../../lib/libraryScope";
import { DRAG_MIME } from "./LibraryNav";
import { LibraryMoveMenu } from "./LibraryMoveMenu";
import { SearchClear } from "./SearchClear";

export const LIBRARY_KINDS: {
  id: LibraryKind | "";
  label: "lib.kind.all" | "lib.kind.markdown" | "lib.kind.html" | "lib.kind.svg" | "lib.kind.mermaid";
}[] = [
  { id: "", label: "lib.kind.all" },
  { id: "markdown", label: "lib.kind.markdown" },
  { id: "html", label: "lib.kind.html" },
  { id: "mermaid", label: "lib.kind.mermaid" },
  { id: "svg", label: "lib.kind.svg" },
];

/** With its margin; a row of a virtual list is as high as one with an excerpt. */
const ROW_HEIGHT = 84;
const OVERSCAN = 8;
/** Longer lists only draw what is seen, and nothing in them moves by itself. */
const VIRTUAL_FROM = 80;
/** About as many rows as are seen at once: those below fold at once (`far`). */
const NEAR = 16;

type CtxState = {
  x: number;
  y: number;
  targetIds: string[];
  page: "main" | "move";
  /** On the "move" page: the notebook whose sections are listed. */
  notebookId: string | null;
};

function kindMetaLabel(kind: LibraryKind): string | null {
  switch (kind) {
    case "html":
      return "HTML";
    case "svg":
      return "SVG";
    case "mermaid":
      return "Mermaid";
    default:
      return null;
  }
}

interface Props {
  listScrollRef?: RefObject<HTMLDivElement | null>;
  collapsed?: boolean;
  scopeMode: LibraryScope["mode"];
  isRecentMode: boolean;
  scopeLabel: string;
  tree: LibraryTree | null;
  /** Changes when `items` answer another question; as long as it stays, rows come, go and trade places. */
  listKey: string;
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
  onOpenMenu?: () => void;
  onOpenMobileNav?: () => void;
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
  listScrollRef,
  collapsed = false,
  scopeMode,
  isRecentMode,
  scopeLabel,
  tree,
  listKey,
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
  onOpenMenu,
  onOpenMobileNav,
}: Props) {
  const t = useT();
  const reduced = useReducedMotion();
  const look = useScopeLook();
  // Not while the whole list slides in: that is its entrance.
  const arrive = { initial: reduced || paneSliding() ? (false as const) : { opacity: 0 }, animate: { opacity: 1 }, transition: fadeSlow };
  const localScrollRef = useRef<HTMLDivElement>(null);
  const scrollRef = listScrollRef ?? localScrollRef;
  const batchMoveBtnRef = useRef<HTMLButtonElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportH, setViewportH] = useState(640);
  const [checkedIds, setCheckedIds] = useState<string[]>([]);
  const [lastAnchorId, setLastAnchorId] = useState<string | null>(null);
  const { menu: ctxMenu, setMenu: setCtxMenu, ref: ctxRef } = useContextMenu<CtxState>();
  const [batchMoveOpen, setBatchMoveOpen] = useState(false);
  const [batchMoveNotebookId, setBatchMoveNotebookId] = useState<string | null>(null);
  const [confirmBatchDelete, setConfirmBatchDelete] = useState<string[] | null>(null);

  const ordered = useMemo(() => orderWithSubpages(items), [items]);
  const checkedSet = useMemo(() => new Set(checkedIds), [checkedIds]);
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
    setCtxMenu({ x: e.clientX, y: e.clientY, targetIds, page: "main", notebookId: null });
  };

  const handleDragStart = (e: React.DragEvent, item: LibraryItemSummary) => {
    const dragIds = checkedSet.has(item.id) ? checkedIds : [item.id];
    e.dataTransfer.setData(DRAG_MIME, JSON.stringify(dragIds));
    e.dataTransfer.effectAllowed = "move";
  };

  const useVirtual = ordered.length > VIRTUAL_FROM;
  // Another list, or another search in it, starts at its top.
  useLayoutEffect(() => {
    if (scrollRef.current) scrollRef.current.scrollTop = 0;
  }, [listKey, search, scrollRef]);
  // Only followed while it matters, so it has to be caught up with.
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!useVirtual || !el) return;
    setScrollTop(el.scrollTop);
    setViewportH(el.clientHeight);
  }, [useVirtual, listKey, scrollRef]);
  const startIdx = useVirtual ? Math.max(0, Math.floor(scrollTop / ROW_HEIGHT) - OVERSCAN) : 0;
  const endIdx = useVirtual
    ? Math.min(ordered.length, Math.ceil((scrollTop + viewportH) / ROW_HEIGHT) + OVERSCAN)
    : ordered.length;
  const visible = ordered.slice(startIdx, endIdx);

  const order = useMemo(() => ordered.map((item) => item.id).join(" "), [ordered]);
  const count = isRecentMode ? recentCanvases.length : ordered.length;

  const moveItems = (ids: string[], sectionId: string, label: string) => {
    onMoveItems(ids, sectionId, label);
    setCheckedIds([]);
    setBatchMoveOpen(false);
    setCtxMenu(null);
  };

  const row = (item: LibraryItemSummary) => {
    const active = item.id === selectedId;
    const checked = checkedSet.has(item.id);
    const excerpt = formatLibraryExcerpt(item.kind, item.excerpt);
    const kindLabel = kindMetaLabel(item.kind);
    const locationLabel =
      scopeMode === "section"
        ? null
        : scopeMode === "notebook"
          ? item.section_name
          : `${item.notebook_name} / ${item.section_name}`;
    const metaParts: string[] = [];
    if (kindLabel) metaParts.push(kindLabel);
    if (locationLabel) metaParts.push(locationLabel);
    if (item.current_version > 1) metaParts.push(`v${item.current_version}`);
    return (
      <button
        key={item.id}
        type="button"
        draggable
        aria-current={active ? "page" : undefined}
        className={`lib-item-row ${active ? "active" : ""} ${checked ? "multi-selected" : ""} ${item.parent_id ? "subpage" : ""}`}
        style={useVirtual ? { height: ROW_HEIGHT - 2 } : undefined}
        onClick={(e) => handleRowClick(e, item)}
        onContextMenu={(e) => handleRowContextMenu(e, item)}
        onDragStart={(e) => handleDragStart(e, item)}
      >
        <div className="lib-item-top">
          {item.pinned && <PinIcon size={11} />}
          <span className="lib-item-title">{item.title}</span>
        </div>
        {excerpt && <div className="lib-item-excerpt">{excerpt}</div>}
        <div className="lib-item-meta">
          <span className="lib-item-meta-left">
            {metaParts.map((part, idx) => (
              <span key={idx} className={idx === 0 && kindLabel ? "lib-item-kind" : "lib-item-loc"}>
                {idx > 0 && <span className="lib-meta-sep">·</span>}
                {part}
              </span>
            ))}
          </span>
          <span className="lib-item-date">{formatDate(item.updated_at)}</span>
        </div>
      </button>
    );
  };

  return (
    <section className="lib-list-pane" aria-label={t("lib.title")} inert={collapsed || undefined}>
      <div className="lib-list-inner">
        <div className="lib-list-top lib-desktop-only">
        <div className="lib-list-top-title">
          <span className="lib-list-scope-name" title={scopeLabel}>
            {scopeLabel}
          </span>
          {!loading && <Rolling className="lib-list-scope-count" text={String(count)} at={count} />}
        </div>
        {!isRecentMode && (
          <button
            type="button"
            className="insp-icon lib-new-btn"
            title={t("lib.newNote")}
            aria-label={t("lib.newNote")}
            onClick={onNewNote}
          >
            <PlusIcon size={15} />
          </button>
        )}
      </div>

      <div className="lib-mobile-header">
        {onOpenMenu && (
          <button
            type="button"
            className="insp-icon mobile-menu-btn"
            aria-label={t("sidebar.openMenu")}
            onClick={onOpenMenu}
          >
            <MenuIcon size={17} />
          </button>
        )}
        <button
          type="button"
          className="lib-mobile-scope-btn"
          onClick={onOpenMobileNav}
        >
          <FolderIcon size={14} />
          <motion.span key={scopeLabel} initial={{ opacity: 0 }} animate={{ opacity: 1 }} transition={fade}>
            {scopeLabel}
          </motion.span>
          <ChevronDown size={13} />
        </button>
        <button
          type="button"
          className="insp-icon lib-new-btn"
          title={t("lib.newNote")}
          aria-label={t("lib.newNote")}
          onClick={onNewNote}
        >
          <PlusIcon size={16} />
        </button>
      </div>

      {!isRecentMode && (
        <div className="lib-list-head">
          <div className="lib-search-box">
            <SearchIcon size={13} />
            <input
              type="text"
              className="lib-search-input"
              placeholder={t("lib.searchPlaceholder")}
              value={search}
              onChange={(e) => onSearchChange(e.target.value)}
            />
            <SearchClear shown={search !== ""} onClear={() => onSearchChange("")} />
          </div>

          <LayoutGroup id="lib-kind-pills">
            <div className="lib-kind-pills" role="tablist">
              {LIBRARY_KINDS.map((k) => {
                const active = kindFilter === k.id;
                return (
                  <button
                    key={k.id || "all"}
                    type="button"
                    role="tab"
                    aria-selected={active}
                    className={`lib-kind-pill ${active ? "active" : ""}`}
                    onClick={() => onKindChange(k.id)}
                  >
                    {active && <motion.span layoutId="lib-kind-active" className="lib-kind-pill-bg" transition={spring} />}
                    <span>{t(k.label)}</span>
                  </button>
                );
              })}
            </div>
          </LayoutGroup>

          <Collapse open={checkedIds.length > 0}>
            <div className="lib-batch-bar">
            <Rolling className="lib-batch-count" text={t("lib.selectedCount", { count: checkedIds.length })} at={checkedIds.length} />
            <div className="lib-batch-actions">
              <button
                ref={batchMoveBtnRef}
                type="button"
                className="btn ghost xs"
                onClick={() => {
                  setBatchMoveNotebookId(null);
                  setBatchMoveOpen((o) => !o);
                }}
              >
                <FolderIcon size={12} />
                <span>{t("lib.moveTo")}</span>
              </button>
              <Popover
                anchor={batchMoveBtnRef}
                open={batchMoveOpen}
                onClose={() => setBatchMoveOpen(false)}
                placement="bottom"
                align="end"
                className="menu-pop lib-slide-pop"
                role="menu"
              >
                <SlideSwap id={batchMoveNotebookId ?? "notebooks"} at={batchMoveNotebookId ? 1 : 0}>
                  <LibraryMoveMenu
                    tree={tree}
                    notebookId={batchMoveNotebookId}
                    onNotebook={setBatchMoveNotebookId}
                    onPick={(sectionId, label) => moveItems(checkedIds, sectionId, label)}
                  />
                </SlideSwap>
              </Popover>

              <button
                type="button"
                className="btn ghost xs"
                title={t("lib.deleteSelected", { count: checkedIds.length })}
                aria-label={t("lib.deleteSelected", { count: checkedIds.length })}
                onClick={() => setConfirmBatchDelete(checkedIds)}
              >
                <TrashIcon size={12} />
              </button>
              <button
                type="button"
                className="btn ghost xs"
                title={t("lib.clearSelection")}
                aria-label={t("lib.clearSelection")}
                onClick={() => {
                  setCheckedIds([]);
                  setBatchMoveOpen(false);
                }}
              >
                <XIcon size={12} />
              </button>
            </div>
          </div>
          </Collapse>
        </div>
      )}

      <div
        ref={scrollRef}
        className="lib-list-scroll"
        onScroll={(e) => {
          if (!useVirtual) return;
          const el = e.currentTarget;
          setScrollTop(el.scrollTop);
          if (el.clientHeight !== viewportH) setViewportH(el.clientHeight);
        }}
      >
        {isRecentMode ? (
          <motion.div {...arrive} key="recent">
            {recentCanvases.length === 0 && !loading && <motion.div {...arrive} className="lib-empty">{t("lib.emptyRecent")}</motion.div>}
            <AnimatePresence initial={false}>
              {recentCanvases.map((entry, idx) => (
                <Fold key={`${entry.session_id}:${entry.canvas_id}`} far={idx >= NEAR}>
                  <div className="lib-recent-card">
                    <div className="lib-recent-info">
                      <div className="lib-recent-title">
                        <span className="lib-kind-badge">{entry.kind}</span>
                        {entry.title}
                      </div>
                      <div className="lib-recent-sub">
                        {entry.session_title || entry.session_id} · v{entry.latest_version} · {formatDate(entry.updated_at)}
                      </div>
                    </div>
                    {entry.library_item_id ? (
                      <button type="button" className="btn ghost sm" onClick={() => onOpenLibraryItem(entry.library_item_id!)}>
                        {t("lib.openInLibrary")}
                      </button>
                    ) : (
                      <button type="button" className="btn primary sm" onClick={() => onPromoteRecent(entry)}>
                        {t("lib.promote")}
                      </button>
                    )}
                  </div>
                </Fold>
              ))}
            </AnimatePresence>
          </motion.div>
        ) : (
          <motion.div {...arrive} key={listKey}>
            {ordered.length === 0 && !loading && (
              <motion.div {...arrive} className="lib-empty">
                <span>{t("lib.emptyList")}</span>
                <button type="button" className="btn primary sm" onClick={onNewNote}>
                  <PlusIcon size={13} />
                  <span>{t("lib.newNote")}</span>
                </button>
              </motion.div>
            )}
            {useVirtual ? (
              <div style={{ position: "relative", height: ordered.length * ROW_HEIGHT }}>
                <div style={{ transform: `translateY(${startIdx * ROW_HEIGHT}px)` }}>{visible.map(row)}</div>
              </div>
            ) : (
              <AnimatePresence initial={false}>
                {ordered.map((item, idx) => (
                  <Fold key={item.id} far={idx >= NEAR}>
                    {/* A saved note goes to the top: it travels there, and the others make room. */}
                    <motion.div layout="position" layoutDependency={order} transition={glide}>
                      {row(item)}
                    </motion.div>
                  </Fold>
                ))}
              </AnimatePresence>
            )}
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
          </motion.div>
        )}
      </div>
      </div>

      {createPortal(
        <AnimatePresence>
          {ctxMenu && (
            <motion.div
              key="lib-ctx-menu"
              ref={ctxRef}
              className="menu-pop lib-ctx-menu lib-slide-pop"
              {...look}
              role="menu"
              style={{ left: ctxMenu.x, top: ctxMenu.y, transformOrigin: "0 0" }}
              variants={reduced ? undefined : grow}
              initial={reduced ? false : "hidden"}
              animate={reduced ? undefined : "shown"}
              exit={reduced ? undefined : "exit"}
              onPointerDown={(e) => e.stopPropagation()}
              onContextMenu={(e) => e.preventDefault()}
            >
              <SlideSwap
                id={`${ctxMenu.page}:${ctxMenu.notebookId ?? ""}`}
                at={ctxMenu.page === "main" ? 0 : ctxMenu.notebookId ? 2 : 1}
              >
                {ctxMenu.page === "main" ? (
                  <div className="menu-list">
                    <button
                      type="button"
                      role="menuitem"
                      className="menu-item"
                      onClick={() => setCtxMenu((prev) => prev && { ...prev, page: "move" })}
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
                ) : (
                  <LibraryMoveMenu
                    tree={tree}
                    notebookId={ctxMenu.notebookId}
                    onNotebook={(notebookId) => setCtxMenu((prev) => prev && { ...prev, notebookId })}
                    onBack={() => setCtxMenu((prev) => prev && { ...prev, page: "main" })}
                    onPick={(sectionId, label) => moveItems(ctxMenu.targetIds, sectionId, label)}
                  />
                )}
              </SlideSwap>
            </motion.div>
          )}
        </AnimatePresence>,
        document.body,
      )}

      <AnimatePresence>
        {confirmBatchDelete && (
          <ConfirmModal
            key="batch-delete"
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
      </AnimatePresence>
    </section>
  );
}
