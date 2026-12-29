import { useCallback, useEffect, useRef, useState } from "react";
import {
  errorText,
  library,
  LIBRARY_CHANGED,
  type LibraryItemDetail,
  type LibraryItemSummary,
  type LibraryKind,
  type LibraryTree,
  type RecentCanvasEntry,
} from "../../api";
import { useToast } from "../../components/common/Toast";
import { navigate } from "../../hooks/useHashRoute";
import { useT } from "../../i18n";
import { LibraryList } from "./LibraryList";
import { LibraryNav, type LibraryScope } from "./LibraryNav";
import { LibraryStage } from "./LibraryStage";

export function LibraryView({
  selectedId: routeId,
  onOpenMenu,
}: {
  selectedId?: string | null;
  onOpenMenu?: () => void;
}) {
  const t = useT();
  const toast = useToast();
  const [tree, setTree] = useState<LibraryTree | null>(null);
  const [scope, setScope] = useState<LibraryScope>({ mode: "all" });
  const [search, setSearch] = useState("");
  const [kindFilter, setKindFilter] = useState<LibraryKind | "">("");
  const [items, setItems] = useState<LibraryItemSummary[]>([]);
  const [recentCanvases, setRecentCanvases] = useState<RecentCanvasEntry[]>([]);
  const [cursor, setCursor] = useState<string | null>(null);
  const [hasMore, setHasMore] = useState(false);
  const [loadingList, setLoadingList] = useState(false);
  const [selectedId, setSelectedId] = useState<string | null>(routeId ?? null);
  const [detail, setDetail] = useState<LibraryItemDetail | null>(null);
  const [navCollapsed, setNavCollapsed] = useState(false);
  const [maximized, setMaximized] = useState(false);
  const [mobileNavOpen, setMobileNavOpen] = useState(false);
  const searchAbortRef = useRef<AbortController | null>(null);

  useEffect(() => {
    if (routeId) setSelectedId(routeId);
  }, [routeId]);

  const loadTree = useCallback(async () => {
    try {
      const next = await library.tree();
      setTree(next);
    } catch (e) {
      toast(errorText(e), "error");
    }
  }, [toast]);

  const loadItems = useCallback(
    async (nextCursor?: string | null) => {
      searchAbortRef.current?.abort();
      const ctrl = new AbortController();
      searchAbortRef.current = ctrl;
      setLoadingList(true);
      try {
        if (scope.mode === "recent") {
          const rows = await library.recentCanvases(60);
          if (!ctrl.signal.aborted) {
            setRecentCanvases(rows);
            setHasMore(false);
            setCursor(null);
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
            setItems(hits);
            setHasMore(false);
            setCursor(null);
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
            limit: 50,
          },
          ctrl.signal,
        );
        if (!ctrl.signal.aborted) {
          setItems((prev) => (nextCursor ? [...prev, ...page.items] : page.items));
          setCursor(page.next_cursor ?? null);
          setHasMore(page.has_more);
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

  // Live refresh when items are saved from Canvas/Chat or updated elsewhere.
  useEffect(() => {
    const onChanged = () => {
      void loadTree();
      void loadItems(null);
    };
    window.addEventListener(LIBRARY_CHANGED, onChanged);
    return () => window.removeEventListener(LIBRARY_CHANGED, onChanged);
  }, [loadTree, loadItems]);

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
        if (!ctrl.signal.aborted) setDetail(d);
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

  const handleNewNote = async () => {
    try {
      const created = await library.createItem({
        section_id: targetSectionId(),
        title: t("lib.titlePlaceholder"),
        kind: "markdown",
        content: "",
      });
      if (scope.mode === "recent") setScope({ mode: "all" });
      setSelectedId(created.id);
      setDetail(created);
      navigate("library", created.id);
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
      setSelectedId(created.id);
      setDetail(created);
      navigate("library", created.id);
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
      setScope({ mode: "all" });
      setSelectedId(saved.id);
      setDetail(saved);
      navigate("library", saved.id);
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleSelectItem = (id: string) => {
    setSelectedId(id);
    navigate("library", id);
  };

  const handleUpdated = (updated: LibraryItemDetail) => {
    setDetail(updated);
    setItems((prev) => prev.map((it) => (it.id === updated.id ? updated : it)));
  };

  const handleDeleted = (id: string) => {
    setItems((prev) => prev.filter((it) => it.id !== id));
    if (selectedId === id) {
      setSelectedId(null);
      setDetail(null);
      navigate("library");
    }
  };

  const handleMoveItems = async (itemIds: string[], sectionId: string, sectionLabel: string) => {
    try {
      const results = await Promise.all(itemIds.map((id) => library.updateItem(id, { section_id: sectionId })));
      if (detail && itemIds.includes(detail.id)) {
        const updated = results.find((r) => r.id === detail.id);
        if (updated) setDetail(updated);
      }
      toast(t("lib.movedToast", { count: itemIds.length, section: sectionLabel }));
      void loadTree();
      void loadItems(null);
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleDeleteItems = async (itemIds: string[]) => {
    try {
      await Promise.all(itemIds.map((id) => library.deleteItem(id)));
      setItems((prev) => prev.filter((it) => !itemIds.includes(it.id)));
      if (selectedId && itemIds.includes(selectedId)) {
        setSelectedId(null);
        setDetail(null);
        navigate("library");
      }
      void loadTree();
    } catch (e) {
      toast(errorText(e), "error");
    }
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

  const shellClass = [
    "lib-shell",
    selectedId ? "has-selection" : "",
    mobileNavOpen ? "mobile-nav-open" : "",
    maximized ? "stage-maximized" : navCollapsed ? "nav-collapsed" : "",
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <div className={shellClass}>
      <LibraryNav
        tree={tree}
        scope={scope}
        onSelectScope={(next) => {
          setScope(next);
          if (next.mode === "recent") {
            setSelectedId(null);
          }
        }}
        onReloadTree={() => void loadTree()}
        onDropItems={(ids, sectionId, label) => void handleMoveItems(ids, sectionId, label)}
        onCloseMobile={mobileNavOpen ? () => setMobileNavOpen(false) : undefined}
      />

      <LibraryList
        isRecentMode={scope.mode === "recent"}
        scopeLabel={scopeLabel}
        tree={tree}
        items={items}
        recentCanvases={recentCanvases}
        selectedId={selectedId}
        search={search}
        kindFilter={kindFilter}
        loading={loadingList}
        hasMore={hasMore}
        onSearchChange={setSearch}
        onKindChange={setKindFilter}
        onSelectItem={handleSelectItem}
        onNewNote={() => void handleNewNote()}
        onLoadMore={() => cursor && void loadItems(cursor)}
        onPromoteRecent={(entry) => void handlePromoteRecent(entry)}
        onOpenLibraryItem={(id) => {
          setScope({ mode: "all" });
          handleSelectItem(id);
        }}
        onMoveItems={(ids, sectionId, label) => void handleMoveItems(ids, sectionId, label)}
        onDeleteItems={(ids) => void handleDeleteItems(ids)}
        onOpenMenu={onOpenMenu}
        onOpenMobileNav={() => setMobileNavOpen(true)}
      />

      <LibraryStage
        item={detail}
        tree={tree}
        navCollapsed={navCollapsed}
        maximized={maximized}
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
        onBackMobile={() => {
          setSelectedId(null);
          navigate("library");
        }}
      />
    </div>
  );
}
