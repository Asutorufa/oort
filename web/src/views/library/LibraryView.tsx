import { useCallback, useEffect, useRef, useState } from "react";
import {
  errorText,
  getCachedLibraryItem,
  library,
  onLibraryChanged,
  type LibraryItemDetail,
  type LibraryItemSummary,
  type LibraryKind,
  type LibraryTree,
  type RecentCanvasEntry,
} from "../../api";
import { useToast } from "../../components/common/Toast";
import { navigate } from "../../hooks/useHashRoute";
import { useMediaQuery } from "../../hooks/useQuoteSelection";
import { useT } from "../../i18n";
import { sideOf, type Side } from "../../lib/pager";
import { selectedIn, sideOfSelected, slidePane } from "../../lib/paneSlide";
import { LIBRARY_KINDS, LibraryList } from "./LibraryList";
import {
  consumePendingLibraryAnchor,
  LibraryLinkContext,
  type LibraryLinkTarget,
  type LibraryScrollTarget,
} from "./LibraryLinkContext";
import { LibraryNav, type LibraryScope } from "./LibraryNav";
import { LibraryStage } from "./LibraryStage";

const PAGE = 50;

export function LibraryView({
  selectedId: routeId,
  onOpenMenu,
}: {
  selectedId?: string | null;
  onOpenMenu?: () => void;
}) {
  const t = useT();
  const toast = useToast();
  const isSingleStage = useMediaQuery("(max-width: 960px)");
  const shellRef = useRef<HTMLDivElement>(null);
  const navRef = useRef<HTMLElement>(null);
  const listScrollRef = useRef<HTMLDivElement>(null);
  const stageRef = useRef<HTMLElement>(null);
  const pendingListSlideRef = useRef<Side | null>(null);
  const selectSeqRef = useRef(0);
  const [tree, setTree] = useState<LibraryTree | null>(null);
  const [scope, setScope] = useState<LibraryScope>({ mode: "all" });
  const [search, setSearch] = useState("");
  const [kindFilter, setKindFilter] = useState<LibraryKind | "">("");
  const [listKey, setListKey] = useState("");
  const [items, setItems] = useState<LibraryItemSummary[]>([]);
  const [recentCanvases, setRecentCanvases] = useState<RecentCanvasEntry[]>([]);
  const [cursor, setCursor] = useState<string | null>(null);
  const [hasMore, setHasMore] = useState(false);
  const [loadingList, setLoadingList] = useState(false);
  const [selectedId, setSelectedId] = useState<string | null>(routeId ?? null);
  const [detail, setDetail] = useState<LibraryItemDetail | null>(null);
  const [scrollTarget, setScrollTarget] = useState<LibraryScrollTarget | null>(null);
  const [navCollapsed, setNavCollapsed] = useState(false);
  const [maximized, setMaximized] = useState(false);
  const [mobileNavOpen, setMobileNavOpen] = useState(false);
  const searchAbortRef = useRef<AbortController | null>(null);

  useEffect(() => {
    if (!routeId) return;
    setSelectedId(routeId);
    const cached = getCachedLibraryItem(routeId);
    setDetail((prev) => (prev?.id === routeId ? prev : cached));
    const pending = consumePendingLibraryAnchor(routeId);
    if (pending && (pending.heading || pending.lineStart)) {
      setScrollTarget((prev) => ({
        heading: pending.heading,
        lineStart: pending.lineStart,
        lineEnd: pending.lineEnd,
        seq: (prev?.seq ?? 0) + 1,
      }));
    }
  }, [routeId]);

  const loadTree = useCallback(async () => {
    try {
      const next = await library.tree();
      setTree(next);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }, [toast]);

  /** `refresh`: how many rows are shown and only have to be brought up to date. */
  const loadItems = useCallback(
    async (nextCursor?: string | null, refresh = 0) => {
      searchAbortRef.current?.abort();
      const ctrl = new AbortController();
      searchAbortRef.current = ctrl;
      if (!refresh) setLoadingList(true);
      try {
        const applyListUpdate = (update: () => void) => {
          const change = () => {
            setListKey(JSON.stringify([scope, kindFilter]));
            update();
          };
          const slideDir = pendingListSlideRef.current;
          pendingListSlideRef.current = null;
          if (!nextCursor && slideDir && listScrollRef.current) {
            slidePane({
              pane: () => listScrollRef.current,
              side: () => slideDir,
              back: "--bg-canvas",
              change,
            });
          } else {
            change();
          }
        };

        if (scope.mode === "recent") {
          const rows = await library.recentCanvases(60);
          if (!ctrl.signal.aborted) {
            applyListUpdate(() => {
              setRecentCanvases(rows);
              setHasMore(false);
              setCursor(null);
            });
          }
          return;
        }

        const q = search.trim();
        if (q) {
          const hits = await library.searchItems(
            {
              q,
              kind: kindFilter,
              notebook_id: scope.mode === "notebook" ? scope.notebookId : scope.mode === "inbox" ? "inbox" : undefined,
              section_id: scope.mode === "section" ? scope.sectionId : undefined,
              limit: 40,
            },
            ctrl.signal,
          );
          if (!ctrl.signal.aborted) {
            applyListUpdate(() => {
              setItems(hits);
              setHasMore(false);
              setCursor(null);
            });
          }
          return;
        }

        const page = await library.listItems(
          {
            notebook_id: scope.mode === "notebook" ? scope.notebookId : scope.mode === "inbox" ? "inbox" : undefined,
            section_id: scope.mode === "section" ? scope.sectionId : undefined,
            pinned: scope.mode === "pinned",
            kind: kindFilter,
            cursor: nextCursor ?? undefined,
            limit: Math.min(Math.max(refresh, PAGE), 200),
          },
          ctrl.signal,
        );
        if (!ctrl.signal.aborted) {
          applyListUpdate(() => {
            setItems((prev) => (nextCursor ? [...prev, ...page.items] : page.items));
            setCursor(page.next_cursor ?? null);
            setHasMore(page.has_more);
          });
        }
      } catch (e) {
        if (!ctrl.signal.aborted) toast(errorText(e), "error");
      } finally {
        if (!ctrl.signal.aborted) setLoadingList(false);
      }
    },
    [scope, search, kindFilter, toast],
  );

  useEffect(() => {
    void loadTree();
  }, [loadTree]);

  // Debounce search queries (150ms) and reload immediately on scope/kind change.
  useEffect(() => {
    const delay = search.trim() ? 150 : 0;
    const timer = window.setTimeout(() => void loadItems(null), delay);
    return () => window.clearTimeout(timer);
  }, [loadItems, search]);

  // Live refresh when items are saved from Canvas/Chat or updated elsewhere. The rows that "Load more" brought stay.
  const shownRef = useRef(0);
  shownRef.current = items.length;
  useEffect(
    () =>
      onLibraryChanged((change) => {
        if (change.tree) void loadTree();
        void loadItems(null, Math.max(shownRef.current, 1));
      }),
    [loadTree, loadItems],
  );

  // Fetch selected item detail on demand (with ETag + LRU cache inside library.getItem).
  useEffect(() => {
    if (!selectedId) {
      setDetail(null);
      return;
    }
    const ctrl = new AbortController();
    void library
      .getItem(selectedId, ctrl.signal)
      .then((d) => {
        if (!ctrl.signal.aborted) {
          setDetail((prev) =>
            prev &&
            prev.id === d.id &&
            prev.updated_at === d.updated_at &&
            prev.current_version === d.current_version &&
            prev.content === d.content
              ? prev
              : d,
          );
        }
      })
      .catch((e) => {
        if (!ctrl.signal.aborted) toast(errorText(e), "error");
      });
    return () => ctrl.abort();
  }, [selectedId, toast]);

  const targetSectionId = (): string | undefined => {
    if (scope.mode === "section") return scope.sectionId;
    if (scope.mode === "notebook") {
      const nb = tree?.notebooks.find((n) => n.id === scope.notebookId);
      return nb?.sections[0]?.id;
    }
    return undefined;
  };

  const openDetailWithSlide = (target: LibraryItemDetail, opts?: { resetRecent?: boolean; desktopSide?: Side }) => {
    const apply = () => {
      if (opts?.resetRecent && scope.mode === "recent") setScope({ mode: "all" });
      setSelectedId(target.id);
      setDetail(target);
      navigate("library", target.id);
    };
    if (isSingleStage) {
      slidePane({
        pane: () => shellRef.current,
        side: () => "right",
        back: "--bg-canvas",
        change: apply,
      });
    } else if (stageRef.current && opts?.desktopSide) {
      const side = opts.desktopSide;
      slidePane({
        pane: () => stageRef.current,
        side: () => side,
        back: "--bg-canvas",
        change: apply,
      });
    } else {
      apply();
    }
  };

  const handleNewNote = async () => {
    try {
      const created = await library.createItem({
        section_id: targetSectionId(),
        title: t("lib.titlePlaceholder"),
        kind: "markdown",
        content: "",
      });
      openDetailWithSlide(created, { resetRecent: true, desktopSide: "below" });
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleAddSubpage = async (parent: LibraryItemDetail) => {
    try {
      const created = await library.createItem({
        section_id: parent.section_id,
        parent_id: parent.id,
        title: t("lib.titlePlaceholder"),
        kind: "markdown",
        content: "",
      });
      openDetailWithSlide(created, { desktopSide: "below" });
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handlePromoteRecent = async (entry: RecentCanvasEntry) => {
    try {
      const saved = await library.promoteCanvas({
        session_id: entry.session_id,
        canvas_id: entry.canvas_id,
      });
      toast(t("lib.savedToast", { title: saved.title }));
      openDetailWithSlide(saved, { resetRecent: true, desktopSide: "right" });
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleSelectItem = async (id: string) => {
    if (id === selectedId) return;
    const seq = ++selectSeqRef.current;
    const prevIdx = selectedId ? items.findIndex((x) => x.id === selectedId) : -1;
    const nextIdx = items.findIndex((x) => x.id === id);
    const desktopSide: Side | undefined =
      prevIdx >= 0 && nextIdx >= 0 ? (nextIdx > prevIdx ? "below" : "above") : undefined;

    const cached = getCachedLibraryItem(id);
    if (cached) {
      openDetailWithSlide(cached, { desktopSide });
      return;
    }

    try {
      const fetched = await library.getItem(id);
      if (selectSeqRef.current !== seq) return;
      openDetailWithSlide(fetched, { desktopSide });
    } catch (e) {
      if (selectSeqRef.current === seq) toast(errorText(e), "error");
    }
  };

  const handleOpenLibraryLink = useCallback(
    (target: LibraryLinkTarget) => {
      const nextTarget: LibraryScrollTarget | null =
        target.heading || target.lineStart
          ? {
              heading: target.heading,
              lineStart: target.lineStart,
              lineEnd: target.lineEnd,
              seq: Date.now(),
            }
          : null;
      if (target.id === selectedId) {
        if (nextTarget) setScrollTarget(nextTarget);
        return;
      }
      setScrollTarget(nextTarget);
      void handleSelectItem(target.id);
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [selectedId, items],
  );

  const handleBackMobile = () => {
    slidePane({
      pane: () => shellRef.current,
      side: () => "left",
      back: "--bg-canvas",
      change: () => {
        setSelectedId(null);
        navigate("library");
      },
    });
  };

  const handleOpenMobileNav = () => {
    slidePane({
      pane: () => shellRef.current,
      side: () => "left",
      back: "--bg-canvas",
      change: () => setMobileNavOpen(true),
    });
  };

  const handleCloseMobileNav = () => {
    slidePane({
      pane: () => shellRef.current,
      side: () => "right",
      back: "--bg-canvas",
      change: () => setMobileNavOpen(false),
    });
  };

  const handleUpdated = (updated: LibraryItemDetail) => {
    setDetail((prev) => (prev && prev.id === updated.id ? updated : prev));
    setItems((prev) => prev.map((it) => (it.id === updated.id ? updated : it)));
  };

  const handleDeleted = (id: string) => {
    const clear = () => {
      setItems((prev) => prev.filter((it) => it.id !== id));
      if (selectedId === id) {
        setSelectedId(null);
        setDetail(null);
        navigate("library");
      }
    };
    if (isSingleStage && selectedId === id) {
      slidePane({
        pane: () => shellRef.current,
        side: () => "left",
        back: "--bg-canvas",
        change: clear,
      });
    } else {
      clear();
    }
  };

  const handleMoveItems = async (itemIds: string[], sectionId: string, sectionLabel: string) => {
    try {
      const results = await Promise.all(itemIds.map((id) => library.updateItem(id, { section_id: sectionId })));
      const updated = results.find((r) => r.id === detail?.id);
      if (updated) setDetail(updated);
      toast(t("lib.movedToast", { count: itemIds.length, section: sectionLabel }));
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleDeleteItems = async (itemIds: string[]) => {
    const results = await Promise.allSettled(itemIds.map((id) => library.deleteItem(id)));
    const gone = new Set(itemIds.filter((_, i) => results[i].status === "fulfilled"));
    setItems((prev) => prev.filter((it) => !gone.has(it.id)));
    if (selectedId && gone.has(selectedId)) {
      setSelectedId(null);
      setDetail(null);
      navigate("library");
    }
    const failed = results.find((r) => r.status === "rejected");
    if (failed) toast(errorText(failed.reason), "error");
  };

  const scopeLabel = (() => {
    switch (scope.mode) {
      case "all":
        return t("lib.view.all");
      case "pinned":
        return t("lib.view.pinned");
      case "inbox":
        return t("lib.view.inbox");
      case "recent":
        return t("lib.view.recentCanvases");
      case "notebook":
        return tree?.notebooks.find((n) => n.id === scope.notebookId)?.name ?? t("lib.notebooks");
      case "section": {
        const nb = tree?.notebooks.find((n) => n.id === scope.notebookId);
        const sec = nb?.sections.find((s) => s.id === scope.sectionId);
        return nb && sec ? `${nb.name} / ${sec.name}` : sec?.name ?? t("lib.notebooks");
      }
    }
  })();

  // Back on the list (or after deleting the item) there is no stage to maximize.
  const stageMaximized = maximized && !(isSingleStage && !selectedId);
  const shellClass = [
    "lib-shell",
    selectedId ? "has-selection" : "",
    mobileNavOpen ? "mobile-nav-open" : "",
    stageMaximized ? "stage-maximized" : navCollapsed ? "nav-collapsed" : "",
  ]
    .filter(Boolean)
    .join(" ");

  const handleKindChange = (next: LibraryKind | "") => {
    if (next === kindFilter) return;
    const prevIdx = LIBRARY_KINDS.findIndex((k) => k.id === kindFilter);
    const nextIdx = LIBRARY_KINDS.findIndex((k) => k.id === next);
    pendingListSlideRef.current = nextIdx > prevIdx ? "right" : "left";
    setKindFilter(next);
  };

  return (
    <div ref={shellRef} className={shellClass}>
      <LibraryNav
        navRef={navRef}
        collapsed={!mobileNavOpen && (stageMaximized || (!isSingleStage && navCollapsed))}
        tree={tree}
        scope={scope}
        onSelectScope={(next, trigger) => {
          const apply = () => {
            setScope(next);
            if (next.mode === "recent") {
              setSelectedId(null);
            }
          };
          if (mobileNavOpen) {
            pendingListSlideRef.current = null;
            slidePane({
              pane: () => shellRef.current,
              side: () => "right",
              back: "--bg-canvas",
              change: () => {
                setMobileNavOpen(false);
                apply();
              },
            });
          } else if (navRef.current && listScrollRef.current && (scope.mode === "recent") !== (next.mode === "recent")) {
            pendingListSlideRef.current = null;
            slidePane({
              pane: () => listScrollRef.current,
              side: sideOfSelected(navRef),
              back: "--bg-canvas",
              change: apply,
            });
          } else {
            const curEl = selectedIn(navRef.current);
            if (curEl && trigger && curEl !== trigger) {
              const a = curEl.getBoundingClientRect();
              const b = trigger.getBoundingClientRect();
              pendingListSlideRef.current = sideOf(
                { x: a.left + a.width / 2, y: a.top + a.height / 2 },
                { x: b.left + b.width / 2, y: b.top + b.height / 2 },
              );
            }
            apply();
          }
        }}
        onDropItems={(ids, sectionId, label) => void handleMoveItems(ids, sectionId, label)}
        onCloseMobile={mobileNavOpen ? handleCloseMobileNav : undefined}
      />

      <LibraryList
        listScrollRef={listScrollRef}
        collapsed={stageMaximized}
        scopeMode={scope.mode}
        isRecentMode={scope.mode === "recent"}
        scopeLabel={scopeLabel}
        tree={tree}
        listKey={listKey}
        items={items}
        recentCanvases={recentCanvases}
        selectedId={selectedId}
        search={search}
        kindFilter={kindFilter}
        loading={loadingList}
        hasMore={hasMore}
        onSearchChange={setSearch}
        onKindChange={handleKindChange}
        onSelectItem={(id) => {
          setScrollTarget(null);
          void handleSelectItem(id);
        }}
        onNewNote={() => void handleNewNote()}
        onLoadMore={() => cursor && void loadItems(cursor)}
        onPromoteRecent={(entry) => void handlePromoteRecent(entry)}
        onOpenLibraryItem={(id) => {
          setScope({ mode: "all" });
          setScrollTarget(null);
          void handleSelectItem(id);
        }}
        onMoveItems={(ids, sectionId, label) => void handleMoveItems(ids, sectionId, label)}
        onDeleteItems={(ids) => void handleDeleteItems(ids)}
        onOpenMenu={onOpenMenu}
        onOpenMobileNav={handleOpenMobileNav}
      />

      <LibraryLinkContext.Provider value={handleOpenLibraryLink}>
        <LibraryStage
          stageRef={stageRef}
          item={detail}
          tree={tree}
          navCollapsed={navCollapsed}
          maximized={maximized}
          scrollTarget={scrollTarget}
          onToggleNav={() => {
            if (maximized) {
              setMaximized(false);
              setNavCollapsed(false);
            } else {
              setNavCollapsed((v) => !v);
            }
          }}
          onToggleMaximize={() => setMaximized((v) => !v)}
          onUpdated={handleUpdated}
          onDeleted={handleDeleted}
          onMoveItem={(id, sectionId, label) => void handleMoveItems([id], sectionId, label)}
          onAddSubpage={(parent) => void handleAddSubpage(parent)}
          onBackMobile={handleBackMobile}
        />
      </LibraryLinkContext.Provider>
    </div>
  );
}
