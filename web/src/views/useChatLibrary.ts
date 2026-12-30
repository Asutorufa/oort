import { useCallback, useEffect, useRef, useState } from "react";
import {
  errorText,
  getCachedLibraryItem,
  invalidateLibraryCache,
  library,
  LIBRARY_CHANGED,
  notifyLibraryChanged,
  type LibraryItemDetail,
  type LibraryTree,
} from "../api";
import type { RawMessage, ToolResult } from "../api/types";
import type { LiveStep } from "../hooks/useSessionStream";
import { useT } from "../i18n";
import { updateDraft } from "../lib/drafts";
import { collectLibrarySaveEvents, consumePendingChatLibraryItem } from "../lib/libraryChat";
import type { LibraryLinkTarget, LibraryScrollTarget } from "./library/LibraryLinkContext";

interface LibraryDetailInput {
  raw: RawMessage[];
}

export function useChatLibrary({
  id,
  detail,
  steps,
  finishedTools,
  isPhone,
  isTablet,
  toast,
  setCanvasOpen,
  setInspector,
  setWorkbenchMode,
}: {
  id: string;
  detail: LibraryDetailInput | null | undefined;
  steps: LiveStep[];
  finishedTools: Record<string, ToolResult>;
  isPhone: boolean;
  isTablet: boolean;
  toast: (message: string, kind?: "error") => void;
  setCanvasOpen: (open: boolean) => void;
  setInspector: (open: boolean) => void;
  setWorkbenchMode: (mode: "files" | "git" | "inspect" | null) => void;
}) {
  const t = useT();
  const [libraryOpen, setLibraryOpen] = useState(false);
  const [libraryMaximized, setLibraryMaximized] = useState(false);
  const [libraryItemId, setLibraryItemId] = useState<string | null>(null);
  const [libraryItem, setLibraryItem] = useState<LibraryItemDetail | null>(null);
  const [libraryTree, setLibraryTree] = useState<LibraryTree | null>(null);
  const [libraryScrollTarget, setLibraryScrollTarget] = useState<LibraryScrollTarget | null>(null);
  const loadSeqRef = useRef(0);
  const pushedHistoryRef = useRef(false);
  const seededSaveCallsRef = useRef(false);
  const seenSaveCallsRef = useRef<Set<string>>(new Set());

  useEffect(() => {
    if (!isTablet || !libraryOpen) setLibraryMaximized(false);
  }, [isTablet, libraryOpen]);

  // Phone full-screen side pane integrates with browser Back gesture (matching useChatCanvas).
  useEffect(() => {
    if (isPhone && libraryOpen && !pushedHistoryRef.current) {
      window.history.pushState({ oortLibraryPane: true }, "");
      pushedHistoryRef.current = true;
    }
  }, [isPhone, libraryOpen]);

  useEffect(() => {
    const onPopState = () => {
      if (pushedHistoryRef.current) {
        pushedHistoryRef.current = false;
        setLibraryOpen(false);
      }
    };
    window.addEventListener("popstate", onPopState);
    return () => window.removeEventListener("popstate", onPopState);
  }, []);

  const closeLibrary = useCallback(() => {
    setLibraryOpen(false);
    if (pushedHistoryRef.current) {
      pushedHistoryRef.current = false;
      window.history.back();
    }
  }, []);

  const fetchItem = useCallback(
    async (itemId: string, bustCache = false) => {
      const seq = ++loadSeqRef.current;
      if (bustCache) invalidateLibraryCache(itemId);
      const cached = !bustCache ? getCachedLibraryItem(itemId) : null;
      if (cached) {
        setLibraryItem((prev) => (prev?.id === cached.id && prev.updated_at === cached.updated_at ? prev : cached));
      }
      try {
        const fresh = await library.getItem(itemId);
        if (loadSeqRef.current === seq) {
          setLibraryItem(fresh);
        }
      } catch (e) {
        if (loadSeqRef.current === seq) toast(errorText(e), "error");
      }
    },
    [toast],
  );

  const ensureTree = useCallback(() => {
    void library
      .tree()
      .then(setLibraryTree)
      .catch(() => {});
  }, []);

  const openLibraryItem = useCallback(
    (itemId: string, opts?: { bustCache?: boolean; target?: LibraryLinkTarget }) => {
      setLibraryItemId(itemId);
      setLibraryOpen(true);
      setCanvasOpen(false);
      setInspector(false);
      setWorkbenchMode(null);
      if (opts?.target && (opts.target.heading || opts.target.lineStart)) {
        setLibraryScrollTarget((prev) => ({
          heading: opts.target!.heading,
          lineStart: opts.target!.lineStart,
          lineEnd: opts.target!.lineEnd,
          seq: (prev?.seq ?? 0) + 1,
        }));
      } else {
        setLibraryScrollTarget(null);
      }
      ensureTree();
      void fetchItem(itemId, opts?.bustCache);
    },
    [ensureTree, fetchItem, setCanvasOpen, setInspector, setWorkbenchMode],
  );

  const openLibraryLink = useCallback(
    (target: LibraryLinkTarget) => {
      openLibraryItem(target.id, { target });
    },
    [openLibraryItem],
  );

  const createAndOpenLibraryNote = useCallback(async () => {
    try {
      const created = await library.createItem({
        title: t("lib.titlePlaceholder"),
        kind: "markdown",
        content: "",
        source_session_id: id,
      });
      const ref = `library:${created.id}`;
      updateDraft(id, (cur) => ({
        mentions: cur.mentions.includes(ref) ? cur.mentions : [...cur.mentions, ref],
      }));
      setLibraryItemId(created.id);
      setLibraryItem(created);
      setLibraryOpen(true);
      setCanvasOpen(false);
      setInspector(false);
      setWorkbenchMode(null);
      ensureTree();
    } catch (e) {
      toast(errorText(e), "error");
    }
  }, [ensureTree, id, setCanvasOpen, setInspector, setWorkbenchMode, t, toast]);

  const handleLibraryUpdated = useCallback((updated: LibraryItemDetail) => {
    setLibraryItem((prev) => (prev && prev.id === updated.id ? updated : prev));
  }, []);

  const handleLibraryDeleted = useCallback(
    (deletedId: string) => {
      if (libraryItemId === deletedId) {
        setLibraryItemId(null);
        setLibraryItem(null);
        closeLibrary();
      }
    },
    [closeLibrary, libraryItemId],
  );

  const handleMoveLibraryItem = useCallback(
    async (itemId: string, sectionId: string, sectionLabel: string) => {
      try {
        const updated = await library.updateItem(itemId, { section_id: sectionId });
        setLibraryItem((prev) => (prev && prev.id === updated.id ? updated : prev));
        toast(t("lib.movedToast", { count: 1, section: sectionLabel }));
        ensureTree();
      } catch (e) {
        toast(errorText(e), "error");
      }
    },
    [ensureTree, t, toast],
  );

  // Auto-open when arriving from Library's "Edit in chat" button.
  useEffect(() => {
    const pending = consumePendingChatLibraryItem();
    if (pending) {
      openLibraryItem(pending);
    }
  }, [id, openLibraryItem]);

  // Reset per-session tool tracking when switching chats.
  useEffect(() => {
    seededSaveCallsRef.current = false;
    seenSaveCallsRef.current = new Set();
  }, [id]);

  // Auto-refresh (and auto-open on desktop/tablet) when the agent finishes `save_library_item`.
  useEffect(() => {
    if (!detail) return;
    const events = collectLibrarySaveEvents(detail.raw, steps, finishedTools);
    if (!seededSaveCallsRef.current) {
      seededSaveCallsRef.current = true;
      for (const ev of events) seenSaveCallsRef.current.add(ev.callId);
      return;
    }
    let latestNew: (typeof events)[number] | null = null;
    for (const ev of events) {
      if (!seenSaveCallsRef.current.has(ev.callId)) {
        seenSaveCallsRef.current.add(ev.callId);
        latestNew = ev;
      }
    }
    if (!latestNew) return;
    invalidateLibraryCache(latestNew.itemId);
    notifyLibraryChanged();
    if (!isPhone) {
      openLibraryItem(latestNew.itemId, { bustCache: true });
    } else if (libraryOpen && libraryItemId === latestNew.itemId) {
      void fetchItem(latestNew.itemId, true);
    }
  }, [detail, steps, finishedTools, isPhone, libraryOpen, libraryItemId, openLibraryItem, fetchItem]);

  // Keep open item fresh if modified elsewhere (e.g. another tab or save).
  useEffect(() => {
    if (!libraryOpen || !libraryItemId) return;
    const onChanged = () => {
      void fetchItem(libraryItemId);
    };
    window.addEventListener(LIBRARY_CHANGED, onChanged);
    return () => window.removeEventListener(LIBRARY_CHANGED, onChanged);
  }, [libraryOpen, libraryItemId, fetchItem]);

  return {
    libraryOpen,
    setLibraryOpen,
    libraryMaximized,
    setLibraryMaximized,
    libraryItemId,
    libraryItem,
    libraryTree,
    libraryScrollTarget,
    openLibraryItem,
    openLibraryLink,
    closeLibrary,
    createAndOpenLibraryNote,
    handleLibraryUpdated,
    handleLibraryDeleted,
    handleMoveLibraryItem,
  };
}
