import { AnimatePresence, motion } from "motion/react";
import { useCallback, useEffect, useId, useMemo, useRef, useState, type Ref } from "react";
import {
  errorText,
  library,
  type LibraryItemDetail,
  type LibraryTree,
  type LibraryVersionMeta,
} from "../../api";
import {
  ArrowLeftIcon,
  ChatBubbleIcon,
  ExternalLinkIcon,
  LayersIcon,
  MaximizeIcon,
  MinimizeIcon,
  PinIcon,
  SidebarIcon,
  Spinner,
  XIcon,
} from "../../brand/Icons";
import { CanvasMarkdownView } from "../../components/canvas/CanvasMarkdownView";
import { CanvasDiffView } from "../../components/canvas/CanvasSourceView";
import { computeLineDiff } from "../../components/canvas/model";
import { buildCanvasSrcdoc } from "../../components/canvas/srcdoc";
import { ConfirmModal, copyText } from "../../components/common";
import { useToast } from "../../components/common/Toast";
import { CanvasShare } from "../../components/share/CanvasShare";
import { SegmentedControl } from "../../components/ui";
import type { CodeEditorHandle } from "../../components/workspace/workbench/CodeEditor";
import { useMermaidSvg } from "../../hooks/useMermaidSvg";
import { navigate } from "../../hooks/useHashRoute";
import { useViewport } from "../../hooks/useViewport";
import { useT } from "../../i18n";
import { NEW_DRAFT, updateDraft } from "../../lib/drafts";
import {
  formatLibraryQuote,
  formatLibrarySuggestion,
  setPendingChatLibraryItem,
  type LibrarySelectionTarget,
} from "../../lib/libraryChat";
import { buildLibraryMarkdownLink, locateSelectionAnchor } from "../../lib/libraryLinks";
import { hashString } from "../../lib/mermaid";
import { fade } from "../../lib/motion";
import { slidePane } from "../../lib/paneSlide";
import { useTheme } from "../../theme/ThemeProvider";
import { LibraryEditor } from "./LibraryEditor";
import type { LibraryScrollTarget } from "./LibraryLinkContext";
import { LibraryQuickPicker } from "./LibraryQuickPicker";
import { LibraryStageMoreMenu } from "./LibraryStageMoreMenu";
import { LibrarySuggestPopover } from "./LibrarySuggestPopover";
import { LibraryTagsModal } from "./LibraryTagsModal";
import { scrollPreviewToTarget } from "./scrollToTarget";
import { extForKind, LibraryStageEmpty, readThemeTokens } from "./stageHelpers";

interface PendingEdit {
  id: string;
  fallbackTitle: string;
  title: string;
  content: string;
  tagsText: string;
}

type StageViewMode = "preview" | "edit" | "diff";
const STAGE_VIEWS: StageViewMode[] = ["preview", "edit", "diff"];

export interface EmbeddedLibraryContext {
  onAsk?: (prompt: string) => Promise<void> | void;
  onQuote?: (text: string) => void;
  onSelectItem: (id: string) => void;
  onNewNote?: () => void;
  onOpenFullLibrary: (id: string) => void;
  onClose: () => void;
}

interface Props {
  stageRef?: Ref<HTMLElement>;
  item: LibraryItemDetail | null;
  tree: LibraryTree | null;
  navCollapsed?: boolean;
  maximized?: boolean;
  onToggleNav?: () => void;
  onToggleMaximize?: () => void;
  onUpdated: (detail: LibraryItemDetail) => void;
  onDeleted: (id: string) => void;
  onMoveItem?: (id: string, sectionId: string, sectionLabel: string) => void;
  onAddSubpage?: (parent: LibraryItemDetail) => void;
  onBackMobile?: () => void;
  scrollTarget?: LibraryScrollTarget | null;
  embedded?: EmbeddedLibraryContext;
}

export function LibraryStage({
  stageRef,
  item,
  tree,
  navCollapsed = false,
  maximized = false,
  onToggleNav,
  onToggleMaximize,
  onUpdated,
  onDeleted,
  onMoveItem,
  onAddSubpage,
  onBackMobile,
  scrollTarget = null,
  embedded,
}: Props) {
  const rootClass = embedded ? "canvas-pane lib-stage lib-stage-embedded" : "lib-stage";
  if (!item) {
    return (
      <LibraryStageEmpty
        stageRef={stageRef}
        rootClass={rootClass}
        embedded={Boolean(embedded)}
        navCollapsed={navCollapsed}
        maximized={maximized}
        onToggleNav={onToggleNav}
        onToggleMaximize={onToggleMaximize}
        onCloseEmbedded={embedded?.onClose}
      />
    );
  }

  return (
    <main ref={stageRef} className={rootClass}>
      {/* Key by item.id so switching items starts immediately with the new item's title, content, and preview (never a stale frame inside slidePane). */}
      <LibraryStageContent
        key={item.id}
        item={item}
        tree={tree}
        navCollapsed={navCollapsed}
        maximized={maximized}
        onToggleNav={onToggleNav}
        onToggleMaximize={onToggleMaximize}
        onUpdated={onUpdated}
        onDeleted={onDeleted}
        onMoveItem={onMoveItem}
        onAddSubpage={onAddSubpage}
        onBackMobile={onBackMobile}
        scrollTarget={scrollTarget}
        embedded={embedded}
      />
    </main>
  );
}

interface ContentProps extends Omit<Props, "stageRef" | "item"> {
  item: LibraryItemDetail;
}

function LibraryStageContent({
  item,
  tree,
  navCollapsed = false,
  maximized = false,
  onToggleNav,
  onToggleMaximize,
  onUpdated,
  onDeleted,
  onMoveItem,
  onAddSubpage,
  onBackMobile,
  scrollTarget = null,
  embedded,
}: ContentProps) {
  const t = useT();
  const toast = useToast();
  const reactId = useId().replace(/:/g, "");
  const { mode, theme } = useTheme();
  const { isCoarse } = useViewport();
  const [viewMode, setViewMode] = useState<StageViewMode>(() =>
    item.kind === "markdown" && item.content.trim().length === 0 ? "edit" : "preview",
  );
  const [title, setTitle] = useState(item.title);
  const [content, setContent] = useState(item.content);
  const [tagsText, setTagsText] = useState(() => item.tags.join(", "));
  const [saveStatus, setSaveStatus] = useState<"idle" | "saving" | "saved">("idle");
  const [versions, setVersions] = useState<LibraryVersionMeta[]>([]);
  const [viewingVersion, setViewingVersion] = useState<number | null>(null);
  const [viewingContent, setViewingContent] = useState<string | null>(null);
  const [prevDiff, setPrevDiff] = useState<{ version: number; content: string } | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [tagsModalOpen, setTagsModalOpen] = useState(false);
  const [switcherOpen, setSwitcherOpen] = useState(false);
  const [suggestedSelection, setSuggestedSelection] = useState<LibrarySelectionTarget | null>(null);
  const switcherBtnRef = useRef<HTMLButtonElement>(null);
  const stageBodyRef = useRef<HTMLDivElement>(null);
  const editorRef = useRef<CodeEditorHandle>(null);
  const pendingRef = useRef<PendingEdit | null>(null);
  const saveTimerRef = useRef<number | null>(null);
  const mountedRef = useRef(true);
  const itemRef = useRef<LibraryItemDetail>(item);
  itemRef.current = item;
  const lastSyncedRef = useRef({
    version: item.current_version,
    updatedAt: item.updated_at,
    title: item.title,
    content: item.content,
    tagsText: item.tags.join(", "),
  });

  const itemId = item.id;
  const itemKind = item.kind;
  const itemStateJson = item.state_json ?? null;
  const itemTagsJoined = item.tags.join(", ");
  const themeTokens = useMemo(() => readThemeTokens(mode, theme), [mode, theme]);

  const flushPending = useCallback(
    async (explicit?: PendingEdit) => {
      if (saveTimerRef.current) {
        window.clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
      const target = explicit ?? pendingRef.current;
      pendingRef.current = null;
      if (!target) return;
      if (mountedRef.current && itemRef.current.id === target.id) setSaveStatus("saving");
      try {
        const parsedTags = target.tagsText
          .split(",")
          .map((s) => s.trim())
          .filter(Boolean);
        const updated = await library.updateItem(target.id, {
          title: target.title.trim() || target.fallbackTitle,
          content: target.content,
          tags: parsedTags,
        });
        if (mountedRef.current && itemRef.current.id === target.id) {
          lastSyncedRef.current = {
            version: updated.current_version,
            updatedAt: updated.updated_at,
            title: updated.title,
            content: updated.content,
            tagsText: updated.tags.join(", "),
          };
          setSaveStatus("saved");
          onUpdated(updated);
        }
      } catch (e) {
        if (mountedRef.current && itemRef.current.id === target.id) setSaveStatus("idle");
        toast(errorText(e), "error");
      }
    },
    [onUpdated, toast],
  );

  const flushPendingRef = useRef(flushPending);
  flushPendingRef.current = flushPending;

  // Flush any pending unsaved edit when switching items or unmounting so no keystrokes are lost.
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (pendingRef.current) void flushPendingRef.current();
    };
  }, []);

  // Load version list for this item (and refresh whenever a new version lands).
  useEffect(() => {
    let cancelled = false;
    void library
      .listVersions(itemId)
      .then((list) => {
        if (!cancelled) setVersions(list);
      })
      .catch(() => {
        if (!cancelled) setVersions([]);
      });
    return () => {
      cancelled = true;
    };
  }, [itemId, item.current_version]);

  // Reflect external server updates to the same item when no local edits are pending.
  useEffect(() => {
    const prev = lastSyncedRef.current;
    if (
      prev.version === item.current_version &&
      prev.updatedAt === item.updated_at &&
      prev.title === item.title &&
      prev.content === item.content &&
      prev.tagsText === itemTagsJoined
    ) {
      return;
    }
    lastSyncedRef.current = {
      version: item.current_version,
      updatedAt: item.updated_at,
      title: item.title,
      content: item.content,
      tagsText: itemTagsJoined,
    };
    if (pendingRef.current) return;
    setTitle(item.title);
    setContent(item.content);
    setTagsText(itemTagsJoined);
  }, [item.current_version, item.updated_at, item.title, item.content, itemTagsJoined]);

  const activeVersionNum = viewingVersion ?? item.current_version;
  const prevVersionMeta = useMemo(() => {
    const older = versions.filter((v) => v.version < activeVersionNum).sort((a, b) => b.version - a.version);
    return older[0] ?? null;
  }, [versions, activeVersionNum]);

  useEffect(() => {
    if (viewMode !== "diff") return;
    if (!prevVersionMeta) {
      setViewMode("preview");
      return;
    }
    if (prevDiff?.version === prevVersionMeta.version) return;
    let cancelled = false;
    void library
      .getVersion(itemId, prevVersionMeta.version)
      .then((d) => {
        if (!cancelled) setPrevDiff({ version: prevVersionMeta.version, content: d.content });
      })
      .catch(() => {
        if (!cancelled) setPrevDiff(null);
      });
    return () => {
      cancelled = true;
    };
  }, [viewMode, prevVersionMeta, prevDiff?.version, itemId]);

  const embeddedAskRef = useRef(embedded?.onAsk);
  embeddedAskRef.current = embedded?.onAsk;

  // Persist window.oort.saveState / handle window.oort.ask from HTML micro-app iframe.
  useEffect(() => {
    if (itemKind !== "html") return;
    const onMsg = (e: MessageEvent) => {
      const d = e.data;
      if (!d || typeof d !== "object") return;
      if (d.type === "oort:canvas:save-state") {
        try {
          const serialized = JSON.stringify(d.data ?? null);
          void library.saveState(itemId, serialized);
        } catch {
          // ignore non-serializable payload
        }
      } else if (d.type === "oort:canvas:ask" && typeof d.prompt === "string" && d.prompt.trim()) {
        const prompt = d.prompt.trim();
        if (embeddedAskRef.current) {
          void embeddedAskRef.current(prompt);
          return;
        }
        const ref = `library:${itemId}`;
        setPendingChatLibraryItem(itemId);
        updateDraft(NEW_DRAFT, (cur) => ({
          text: prompt,
          mentions: cur.mentions.includes(ref) ? cur.mentions : [...cur.mentions, ref],
        }));
        navigate("chat", "new");
      }
    };
    window.addEventListener("message", onMsg);
    return () => window.removeEventListener("message", onMsg);
  }, [itemId, itemKind]);

  const activeContent = viewingContent ?? content;

  // Scroll to referenced heading or line range when navigating via a `library:<id>#...` link.
  useEffect(() => {
    if (!scrollTarget) return;
    if (viewMode === "edit") {
      if (scrollTarget.lineStart) {
        const timer = window.setTimeout(() => editorRef.current?.jumpToLine(scrollTarget.lineStart!), 40);
        return () => window.clearTimeout(timer);
      }
      return;
    }
    if (viewMode !== "preview" || itemKind !== "markdown") return;
    let cleanup = () => {};
    const timer = window.setTimeout(() => {
      cleanup = scrollPreviewToTarget(stageBodyRef.current, activeContent, scrollTarget);
    }, 60);
    return () => {
      window.clearTimeout(timer);
      cleanup();
    };
  }, [scrollTarget, viewMode, itemKind, activeContent]);

  // Compile Mermaid diagrams with Oort's theme tokens (matching CanvasPane).
  const mermaid = useMermaidSvg({
    enabled: itemKind === "mermaid" && viewMode === "preview",
    code: activeContent,
    mode,
    theme,
    tokens: themeTokens,
    idPrefix: `lib_mmd_${reactId}`,
  });

  const diffLines = useMemo(() => {
    if (viewMode !== "diff" || !prevVersionMeta || prevDiff?.version !== prevVersionMeta.version) return [];
    return computeLineDiff(prevDiff.content, activeContent);
  }, [viewMode, prevVersionMeta, prevDiff, activeContent]);

  const scheduleAutosave = (nextTitle: string, nextContent: string, nextTagsText: string) => {
    const cur = itemRef.current;
    pendingRef.current = {
      id: cur.id,
      fallbackTitle: cur.title,
      title: nextTitle,
      content: nextContent,
      tagsText: nextTagsText,
    };
    setSaveStatus("idle");
    if (saveTimerRef.current) window.clearTimeout(saveTimerRef.current);
    saveTimerRef.current = window.setTimeout(() => {
      saveTimerRef.current = null;
      void flushPending();
    }, 800);
  };

  const parsedTags = useMemo(
    () =>
      tagsText
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean),
    [tagsText],
  );

  const initialAppState = useMemo(() => {
    if (!itemStateJson) return undefined;
    try {
      return JSON.parse(itemStateJson);
    } catch {
      return undefined;
    }
  }, [itemStateJson]);

  const iframeSrcdoc = useMemo(() => {
    if (itemKind !== "html" && itemKind !== "svg" && itemKind !== "mermaid") return null;
    if (itemKind === "mermaid" && mermaid.loading) return null;
    return buildCanvasSrcdoc({
      kind: itemKind,
      content: activeContent,
      mode,
      tokens: themeTokens,
      initialState: initialAppState,
      mermaidSvg: itemKind === "mermaid" ? mermaid.svg : null,
      mermaidError: itemKind === "mermaid" ? mermaid.error : null,
    });
  }, [itemKind, activeContent, mode, themeTokens, initialAppState, mermaid.loading, mermaid.svg, mermaid.error]);

  const iframeKey = useMemo(
    () =>
      iframeSrcdoc === null
        ? null
        : `${item.id}-${viewingVersion ?? item.current_version}-${mode}-${theme}-${hashString(iframeSrcdoc)}`,
    [item.id, viewingVersion, item.current_version, mode, theme, iframeSrcdoc],
  );

  const handleTogglePin = async () => {
    try {
      const updated = await library.updateItem(item.id, { pinned: !item.pinned });
      onUpdated(updated);
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleSelectVersion = async (ver: number) => {
    const prevVer = viewingVersion ?? item.current_version;
    if (ver === prevVer) return;
    const side = ver > prevVer ? "above" : "below";
    if (ver === item.current_version) {
      slidePane({
        pane: () => stageBodyRef.current,
        side: () => side,
        back: "--bg-canvas",
        change: () => {
          setViewingVersion(null);
          setViewingContent(null);
        },
      });
      return;
    }
    try {
      const detail = await library.getVersion(item.id, ver);
      slidePane({
        pane: () => stageBodyRef.current,
        side: () => side,
        back: "--bg-canvas",
        change: () => {
          setViewingVersion(ver);
          setViewingContent(detail.content);
          setViewMode("preview");
        },
      });
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleRestoreVersion = async (ver: number) => {
    try {
      const restored = await library.restoreVersion(item.id, ver);
      setViewingVersion(null);
      setViewingContent(null);
      setContent(restored.content);
      onUpdated(restored);
      toast(t("lib.restoredToast", { version: ver }));
      const list = await library.listVersions(item.id);
      setVersions(list);
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleEditInChat = () => {
    const ref = `library:${item.id}`;
    setPendingChatLibraryItem(item.id);
    updateDraft(NEW_DRAFT, (cur) => ({
      mentions: cur.mentions.includes(ref) ? cur.mentions : [...cur.mentions, ref],
    }));
    navigate("chat", "new");
  };

  const handleCopyItemLink = useCallback(() => {
    void copyText(buildLibraryMarkdownLink(title || item.title, item.id)).then(() => toast(t("lib.linkCopied")));
  }, [title, item.title, item.id, toast, t]);

  const handleCopySelectionLink = useCallback(
    (selectedText: string) => {
      const anchor = locateSelectionAnchor(activeContent, selectedText);
      const compact = selectedText.replace(/\s+/g, " ").trim();
      const label = anchor.heading ?? (compact.length > 40 ? `${compact.slice(0, 39)}…` : compact) ?? (title || item.title);
      void copyText(buildLibraryMarkdownLink(label, item.id, anchor)).then(() => toast(t("lib.linkCopied")));
    },
    [activeContent, title, item.title, item.id, toast, t],
  );

  const handleCopyEditorLink = useCallback(
    (sel: { startLine: number; endLine: number; text: string }) => {
      const compact = sel.text.replace(/\s+/g, " ").trim();
      const label = (compact.length > 40 ? `${compact.slice(0, 39)}…` : compact) || title || item.title;
      void copyText(
        buildLibraryMarkdownLink(label, item.id, { lineStart: sel.startLine, lineEnd: sel.endLine }),
      ).then(() => toast(t("lib.linkCopied")));
    },
    [title, item.title, item.id, toast, t],
  );

  const handleSubmitSuggestion = async (note: string) => {
    if (!embedded?.onAsk || !suggestedSelection) return;
    await flushPending();
    await embedded.onAsk(
      formatLibrarySuggestion(
        item.id,
        title || item.title,
        activeVersionNum,
        suggestedSelection.text,
        note,
        suggestedSelection,
      ),
    );
  };

  const saveTagsModal = async (merged: string[]) => {
    setTagsText(merged.join(", "));
    setTagsModalOpen(false);
    try {
      const updated = await library.updateItem(item.id, { tags: merged });
      onUpdated(updated);
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleDelete = async () => {
    try {
      pendingRef.current = null;
      await library.deleteItem(item.id);
      setConfirmDelete(false);
      onDeleted(item.id);
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const viewOptions: Array<{ value: StageViewMode; label: string }> = [
    { value: "preview", label: t("lib.preview") },
    { value: "edit", label: t("lib.edit") },
    ...(prevVersionMeta ? [{ value: "diff" as const, label: t("lib.diff") }] : []),
  ];

  return (
    <>
      <div className="lib-stage-bar">
        <div className="lib-stage-left">
          {embedded ? (
            <>
              <button
                type="button"
                className="btn ghost canvas-mobile-back"
                title={t("common.close")}
                aria-label={t("common.close")}
                onClick={embedded.onClose}
              >
                <ArrowLeftIcon size={15} />
              </button>
              <button
                ref={switcherBtnRef}
                type="button"
                className={`insp-icon ${switcherOpen ? "on" : ""}`}
                title={t("lib.switchItem")}
                aria-label={t("lib.switchItem")}
                aria-haspopup="dialog"
                aria-expanded={switcherOpen}
                onClick={() => setSwitcherOpen((o) => !o)}
              >
                <LayersIcon size={14} />
              </button>
              <LibraryQuickPicker
                anchor={switcherBtnRef}
                open={switcherOpen}
                activeId={item.id}
                align="start"
                onClose={() => setSwitcherOpen(false)}
                onSelect={embedded.onSelectItem}
                onNewNote={embedded.onNewNote}
              />
            </>
          ) : (
            <>
              <button
                type="button"
                className="insp-icon lib-mobile-back"
                title={t("lib.backToList")}
                aria-label={t("lib.backToList")}
                onClick={onBackMobile}
              >
                <ArrowLeftIcon size={16} />
              </button>

              <button
                type="button"
                className={`insp-icon lib-desktop-only ${navCollapsed && !maximized ? "on" : ""}`}
                title={t("lib.toggleNav")}
                aria-label={t("lib.toggleNav")}
                onClick={onToggleNav}
              >
                <SidebarIcon size={14} />
              </button>
            </>
          )}

          <input
            className="lib-title-inline"
            value={title}
            placeholder={t("lib.titlePlaceholder")}
            onChange={(e) => {
              const next = e.target.value;
              setTitle(next);
              scheduleAutosave(next, content, tagsText);
            }}
          />
        </div>

        <div className="lib-stage-right">
          <AnimatePresence>
            {viewingVersion !== null && viewingVersion !== item.current_version && (
              <motion.div
                key="ver-pill"
                className="lib-ver-pill"
                initial={{ opacity: 0, scale: 0.96 }}
                animate={{ opacity: 1, scale: 1 }}
                exit={{ opacity: 0, scale: 0.96 }}
                transition={fade}
              >
                <span>v{viewingVersion}</span>
                <button
                  type="button"
                  className="btn primary xs"
                  onClick={() => void handleRestoreVersion(viewingVersion)}
                >
                  {t("lib.restoreVersion", { version: viewingVersion })}
                </button>
                <button
                  type="button"
                  className="btn ghost xs"
                  onClick={() => {
                    slidePane({
                      pane: () => stageBodyRef.current,
                      side: () => "above",
                      back: "--bg-canvas",
                      change: () => {
                        setViewingVersion(null);
                        setViewingContent(null);
                      },
                    });
                  }}
                >
                  {t("lib.backToLatest")}
                </button>
              </motion.div>
            )}
          </AnimatePresence>

          {saveStatus === "saving" && <span className="lib-nav-count lib-desktop-only">{t("lib.saving")}</span>}
          {saveStatus === "saved" && <span className="lib-nav-count lib-desktop-only">{t("lib.saved")}</span>}

          <SegmentedControl<StageViewMode>
            value={viewMode}
            options={viewOptions}
            onChange={(nextMode) => {
              if (nextMode === viewMode) return;
              const side = STAGE_VIEWS.indexOf(nextMode) > STAGE_VIEWS.indexOf(viewMode) ? "right" : "left";
              slidePane({
                pane: () => stageBodyRef.current,
                side: () => side,
                back: "--bg-canvas",
                change: () => {
                  if (nextMode === "edit") {
                    setViewingVersion(null);
                    setViewingContent(null);
                  }
                  setViewMode(nextMode);
                },
              });
            }}
            ariaLabel={t("lib.edit")}
          />

          {!embedded && (
            <>
              <button
                type="button"
                className="insp-icon lib-desktop-only"
                title={t("lib.editInChat")}
                aria-label={t("lib.editInChat")}
                onClick={handleEditInChat}
              >
                <ChatBubbleIcon size={14} />
              </button>

              <button
                type="button"
                className={`insp-icon lib-desktop-only ${item.pinned ? "on" : ""}`}
                title={item.pinned ? t("lib.unpin") : t("lib.pin")}
                aria-label={item.pinned ? t("lib.unpin") : t("lib.pin")}
                onClick={() => void handleTogglePin()}
              >
                <PinIcon size={14} />
              </button>
            </>
          )}

          <CanvasShare
            sessionId={item.source_session_id ?? ""}
            canvasId={item.id}
            version={activeVersionNum}
            inline
            kind={item.kind}
            title={item.title}
            content={activeContent}
            disabled={!activeContent.trim()}
          />

          {onToggleMaximize && (
            <button
              type="button"
              className={`insp-icon lib-desktop-only ${maximized ? "on" : ""}`}
              title={maximized ? t("lib.restoreLayout") : t("lib.maximize")}
              aria-label={maximized ? t("lib.restoreLayout") : t("lib.maximize")}
              onClick={onToggleMaximize}
            >
              {maximized ? <MinimizeIcon size={14} /> : <MaximizeIcon size={14} />}
            </button>
          )}

          <LibraryStageMoreMenu
            item={item}
            tree={tree}
            versions={versions}
            viewingVersion={viewingVersion}
            tagCount={parsedTags.length}
            embedded={Boolean(embedded)}
            onEditInChat={handleEditInChat}
            onCopyLink={handleCopyItemLink}
            onTogglePin={() => void handleTogglePin()}
            onSelectVersion={(v) => void handleSelectVersion(v)}
            onOpenTags={() => setTagsModalOpen(true)}
            onAddSubpage={onAddSubpage}
            onMoveItem={onMoveItem}
            onRequestDelete={() => setConfirmDelete(true)}
          />

          {embedded && (
            <>
              <button
                type="button"
                className="insp-icon lib-desktop-only"
                title={t("lib.openInFullLibrary")}
                aria-label={t("lib.openInFullLibrary")}
                onClick={() => embedded.onOpenFullLibrary(item.id)}
              >
                <ExternalLinkIcon size={14} />
              </button>
              <button
                type="button"
                className="insp-icon lib-desktop-only"
                title={t("common.close")}
                aria-label={t("common.close")}
                onClick={embedded.onClose}
              >
                <XIcon size={15} />
              </button>
            </>
          )}
        </div>
      </div>

      <div ref={stageBodyRef} className="lib-stage-body">
        {viewMode === "edit" ? (
          <LibraryEditor
            editorRef={editorRef}
            itemId={item.id}
            kind={item.kind}
            path={`${item.title || "note"}.${extForKind(item.kind)}`}
            value={content}
            onChange={(next) => {
              setContent(next);
              scheduleAutosave(title, next, tagsText);
            }}
            onSave={() =>
              void flushPending({
                id: item.id,
                fallbackTitle: item.title,
                title,
                content,
                tagsText,
              })
            }
            onQuoteSelection={
              embedded?.onQuote
                ? (sel) => {
                    embedded.onQuote?.(formatLibraryQuote(title || item.title, activeVersionNum, sel.text, sel));
                    toast(t("wb.quoteToChat"));
                  }
                : undefined
            }
            onSuggestSelection={embedded?.onAsk ? (sel) => setSuggestedSelection(sel) : undefined}
            onCopyLinkSelection={handleCopyEditorLink}
          />
        ) : viewMode === "diff" && prevVersionMeta ? (
          prevDiff?.version === prevVersionMeta.version ? (
            <CanvasDiffView
              diffLines={diffLines}
              kind={item.kind}
              prevVersion={prevVersionMeta.version}
              currVersion={activeVersionNum}
            />
          ) : (
            <div className="lib-empty">
              <Spinner size={16} />
            </div>
          )
        ) : item.kind === "markdown" ? (
          <div className="lib-md-embedded-wrap">
            <CanvasMarkdownView
              content={activeContent}
              pickMode={false}
              hasPicked={false}
              isTouch={isCoarse}
              onPick={() => {}}
              onCopyLink={handleCopySelectionLink}
              onQuote={
                embedded?.onQuote
                  ? (sel) => {
                      embedded.onQuote?.(formatLibraryQuote(title || item.title, activeVersionNum, sel));
                      toast(t("wb.quoteToChat"));
                    }
                  : undefined
              }
              onSuggestEdit={embedded?.onAsk ? (text) => setSuggestedSelection({ text }) : undefined}
            />
          </div>
        ) : item.kind === "mermaid" && mermaid.loading ? (
          <div className="lib-empty">
            <Spinner size={16} />
          </div>
        ) : (
          <iframe
            key={iframeKey ?? undefined}
            className="lib-iframe"
            sandbox="allow-scripts"
            title={item.title}
            srcDoc={iframeSrcdoc ?? ""}
          />
        )}

        {suggestedSelection && embedded?.onAsk && (
          <LibrarySuggestPopover
            selection={suggestedSelection.text}
            lineRange={suggestedSelection}
            onSubmit={handleSubmitSuggestion}
            onClose={() => setSuggestedSelection(null)}
          />
        )}
      </div>

      <AnimatePresence>
        {tagsModalOpen && (
          <LibraryTagsModal
            key="tags-modal"
            initialTags={parsedTags}
            onSave={saveTagsModal}
            onClose={() => setTagsModalOpen(false)}
          />
        )}

        {confirmDelete && (
          <ConfirmModal
            key="delete-item"
            title={t("lib.deleteItem")}
            body={t("lib.deleteItemConfirm", { title: item.title })}
            confirmLabel={t("common.delete")}
            cancelLabel={t("common.cancel")}
            danger
            onConfirm={() => void handleDelete()}
            onClose={() => setConfirmDelete(false)}
          />
        )}
      </AnimatePresence>
    </>
  );
}
