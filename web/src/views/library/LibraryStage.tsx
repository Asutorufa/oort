import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type Ref } from "react";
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
  DiffIcon,
  EyeIcon,
  LayersIcon,
  MaximizeIcon,
  MinimizeIcon,
  PencilIcon,
  PinIcon,
  SidebarIcon,
  Spinner,
  XIcon,
} from "../../brand/Icons";
import { AnnotatePopover } from "../../components/canvas/AnnotatePopover";
import { CanvasMarkdownView } from "../../components/canvas/CanvasMarkdownView";
import { CanvasDiffView } from "../../components/canvas/CanvasSourceView";
import { computeLineDiff } from "../../components/canvas/model";
import { buildCanvasSrcdoc } from "../../components/canvas/srcdoc";
import { readThemeTokens } from "../../components/canvas/themeTokens";
import { ConfirmModal, copyText } from "../../components/common";
import { useToast } from "../../components/common/Toast";
import { CanvasShare } from "../../components/share/CanvasShare";
import { Rolling } from "../../components/ui";
import type { CodeEditorHandle } from "../../components/workspace/workbench/CodeEditor";
import { useMermaidSvg } from "../../hooks/useMermaidSvg";
import { useViewport } from "../../hooks/useViewport";
import { useT } from "../../i18n";
import {
  formatLibraryQuote,
  formatLibrarySuggestion,
  type LibrarySelectionTarget,
} from "../../lib/libraryChat";
import { buildLibraryMarkdownLink, locateSelectionAnchor } from "../../lib/libraryLinks";
import { hashString } from "../../lib/mermaid";
import { foldWidth } from "../../lib/motion";
import type { Side } from "../../lib/pager";
import { slidePane } from "../../lib/paneSlide";
import { IS_MAC, LIBRARY_EDIT_SHORTCUT, useGlobalShortcuts } from "../../lib/shortcuts";
import { useTheme } from "../../theme/ThemeProvider";
import { LibraryEditor } from "./LibraryEditor";
import type { LibraryScrollTarget } from "./LibraryLinkContext";
import { LibraryQuickPicker } from "./LibraryQuickPicker";
import { LibraryStageMoreMenu } from "./LibraryStageMoreMenu";
import { LibraryTagsModal } from "./LibraryTagsModal";
import { scrollPreviewToTarget } from "./scrollToTarget";
import { extForKind, LibraryStageEmpty, linkLabel, openInNewChat } from "./stageHelpers";
import { useAppBridge } from "./useAppBridge";
import { useItemDraft } from "./useItemDraft";

type StageViewMode = "preview" | "edit" | "diff";
const STAGE_VIEWS: StageViewMode[] = ["preview", "edit", "diff"];

interface EmbeddedLibraryContext {
  onAsk?: (prompt: string) => Promise<void> | void;
  onQuote?: (text: string) => void;
  onSelectItem: (id: string) => void;
  onNewNote?: (sectionId?: string) => void;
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
  const reduced = useReducedMotion() ?? false;
  const [viewMode, setViewMode] = useState<StageViewMode>(() =>
    item.kind === "markdown" && item.content.trim().length === 0 ? "edit" : "preview",
  );
  const onSaveError = useCallback((message: string) => toast(message, "error"), [toast]);
  const { title, content, status: saveStatus, edit, flush, discard, settleTitle } = useItemDraft(item, onUpdated, onSaveError);
  const [versions, setVersions] = useState<LibraryVersionMeta[]>([]);
  const [viewingVersion, setViewingVersion] = useState<number | null>(null);
  const [viewingContent, setViewingContent] = useState<string | null>(null);
  const [prevDiff, setPrevDiff] = useState<{ version: number; content: string } | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [tagsModalOpen, setTagsModalOpen] = useState(false);
  const [switcherOpen, setSwitcherOpen] = useState(false);
  const [suggestedSelection, setSuggestedSelection] = useState<LibrarySelectionTarget | null>(null);
  /** The editor was asked for from the keyboard. */
  const typeNext = useRef(false);
  const barRef = useRef<HTMLDivElement>(null);
  /** Too narrow for the title and every button. */
  const [compact, setCompact] = useState(false);
  useLayoutEffect(() => {
    const bar = barRef.current;
    if (!bar) return;
    const measure = () => bar.offsetWidth > 0 && setCompact(bar.offsetWidth < (isCoarse ? 520 : 440));
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(bar);
    return () => ro.disconnect();
  }, [isCoarse]);
  const switcherBtnRef = useRef<HTMLButtonElement>(null);
  const stageBodyRef = useRef<HTMLDivElement>(null);
  const editorRef = useRef<CodeEditorHandle>(null);
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const readAppState = useAppBridge(item, iframeRef, embedded?.onAsk);

  const itemId = item.id;
  const itemKind = item.kind;
  const themeTokens = useMemo(() => readThemeTokens(mode, theme), [mode, theme]);

  const slideBody = (side: Side, change: () => void) =>
    slidePane({ pane: () => stageBodyRef.current, side: () => side, back: "--bg-canvas", change });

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

  const activeVersionNum = viewingVersion ?? item.current_version;
  // Newest first.
  const prevVersionMeta = useMemo(
    () => versions.find((v) => v.version < activeVersionNum) ?? null,
    [versions, activeVersionNum],
  );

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

  // The frame is keyed by what it shows: a new document in the same frame would add to the history.
  const frame = useMemo(() => {
    if (viewMode !== "preview" || itemKind === "markdown" || (itemKind === "mermaid" && mermaid.loading)) return null;
    const srcdoc = buildCanvasSrcdoc({
      kind: itemKind,
      content: activeContent,
      mode,
      tokens: themeTokens,
      initialState: readAppState(),
      mermaidSvg: itemKind === "mermaid" ? mermaid.svg : null,
      mermaidError: itemKind === "mermaid" ? mermaid.error : null,
    });
    return { srcdoc, key: hashString(srcdoc) };
  }, [viewMode, itemKind, activeContent, mode, themeTokens, readAppState, mermaid.loading, mermaid.svg, mermaid.error]);

  const handleTogglePin = async () => {
    try {
      const updated = await library.updateItem(item.id, { pinned: !item.pinned });
      onUpdated(updated);
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const showLatest = () => {
    setViewingVersion(null);
    setViewingContent(null);
  };

  const handleSelectVersion = async (ver: number) => {
    if (ver === activeVersionNum) return;
    const side = ver > activeVersionNum ? "above" : "below";
    if (ver === item.current_version) return slideBody(side, showLatest);
    try {
      const detail = await library.getVersion(item.id, ver);
      slideBody(side, () => {
        setViewingVersion(ver);
        setViewingContent(detail.content);
        setViewMode("preview");
      });
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleRestoreVersion = async (ver: number) => {
    // What was typed last becomes a version of its own first.
    if (!(await flush())) return;
    try {
      const restored = await library.restoreVersion(item.id, ver);
      discard();
      showLatest();
      onUpdated(restored);
      toast(t("lib.restoredToast", { version: ver }));
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const shownTitle = title.trim() || item.title;

  const copyLink = (label: string, target?: { heading?: string; lineStart?: number; lineEnd?: number }) =>
    void copyText(buildLibraryMarkdownLink(label, item.id, target)).then(() => toast(t("lib.linkCopied")));

  const handleCopySelectionLink = (selectedText: string) => {
    const anchor = locateSelectionAnchor(activeContent, selectedText);
    copyLink(anchor.heading ?? (linkLabel(selectedText) || shownTitle), anchor);
  };

  const quote = (text: string, range?: { startLine?: number; endLine?: number }) => {
    embedded?.onQuote?.(formatLibraryQuote(shownTitle, activeVersionNum, text, range));
    toast(t("wb.quoteToChat"));
  };

  const handleSubmitSuggestion = async (note: string) => {
    if (!embedded?.onAsk || !suggestedSelection) return;
    // The agent patches what the server has.
    if (!(await flush())) return false;
    await embedded.onAsk(
      formatLibrarySuggestion(item.id, shownTitle, activeVersionNum, suggestedSelection.text, note, suggestedSelection),
    );
  };

  const handleSaveTags = async (tags: string[]) => {
    setTagsModalOpen(false);
    try {
      onUpdated(await library.updateItem(item.id, { tags }));
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleDelete = async () => {
    // Nothing typed is lost if the item stays after all.
    await flush();
    try {
      await library.deleteItem(item.id);
      discard();
      setConfirmDelete(false);
      onDeleted(item.id);
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const suggestRange = suggestedSelection?.startLine
    ? suggestedSelection.endLine && suggestedSelection.endLine !== suggestedSelection.startLine
      ? ` · L${suggestedSelection.startLine}-L${suggestedSelection.endLine}`
      : ` · L${suggestedSelection.startLine}`
    : "";

  const shareTarget = {
    sessionId: item.source_session_id ?? "",
    canvasId: item.id,
    version: activeVersionNum,
    inline: true,
    kind: item.kind,
    title: shownTitle,
    content: activeContent,
  };

  const showView = (next: StageViewMode) => {
    if (next === viewMode) return;
    const side = STAGE_VIEWS.indexOf(next) > STAGE_VIEWS.indexOf(viewMode) ? "right" : "left";
    slideBody(side, () => {
      if (next === "edit") showLatest();
      setViewMode(next);
    });
  };
  const toggleEdit = () => showView(viewMode === "edit" ? "preview" : "edit");
  const toggleDiff = () => showView(viewMode === "diff" ? "preview" : "diff");
  const editLabel = t(viewMode === "edit" ? "lib.preview" : "lib.edit");

  useGlobalShortcuts({
    toggleLibraryEdit: (e) => {
      // On a Mac Ctrl+E goes to the end of the line.
      if (IS_MAC && !e.metaKey) return false;
      // Another view, or a dialog, can be in front.
      const bar = barRef.current;
      if (!bar || bar.getClientRects().length === 0 || bar.closest("[inert]") || document.querySelector('[aria-modal="true"]')) return false;
      typeNext.current = viewMode !== "edit";
      toggleEdit();
    },
  });
  useEffect(() => {
    if (viewMode === "edit" && typeNext.current) editorRef.current?.focus();
    typeNext.current = false;
  }, [viewMode]);

  return (
    <>
      <div ref={barRef} className="lib-stage-bar">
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
            title={shownTitle}
            aria-label={t("lib.titlePlaceholder")}
            placeholder={t("lib.titlePlaceholder")}
            onChange={(e) => edit({ title: e.target.value })}
            onBlur={settleTitle}
          />
        </div>

        <div className="lib-stage-right">
          <AnimatePresence>
            {viewingVersion !== null && viewingVersion !== item.current_version && (
              <motion.div key="ver-pill" className="lib-ver-pill" {...foldWidth(reduced)}>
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
                  onClick={() => slideBody("above", showLatest)}
                >
                  {t("lib.backToLatest")}
                </button>
              </motion.div>
            )}
          </AnimatePresence>

          <AnimatePresence initial={false}>
            {saveStatus !== "idle" && (
              <motion.span key="save-state" className="lib-save-state lib-desktop-only" role="status" {...foldWidth(reduced)}>
                <Rolling text={t(saveStatus === "saving" ? "lib.saving" : "lib.saved")} at={saveStatus === "saving" ? 0 : 1} />
              </motion.span>
            )}
          </AnimatePresence>

          <button type="button" className="insp-icon" title={`${editLabel} (${LIBRARY_EDIT_SHORTCUT})`} aria-label={editLabel} onClick={toggleEdit}>
            {viewMode === "edit" ? <EyeIcon size={15} /> : <PencilIcon size={14} />}
          </button>
          {prevVersionMeta && !compact && (
            <button
              type="button"
              className={`insp-icon ${viewMode === "diff" ? "on" : ""}`}
              title={t("lib.diff")}
              aria-label={t("lib.diff")}
              aria-pressed={viewMode === "diff"}
              onClick={toggleDiff}
            >
              <DiffIcon size={14} />
            </button>
          )}
          <span className="pane-div" aria-hidden="true" />

          {!embedded && !compact && (
            <>
              <button
                type="button"
                className="insp-icon"
                title={t("lib.editInChat")}
                aria-label={t("lib.editInChat")}
                onClick={() => openInNewChat(item.id)}
              >
                <ChatBubbleIcon size={14} />
              </button>

              <button
                type="button"
                className={`insp-icon ${item.pinned ? "on" : ""}`}
                title={item.pinned ? t("lib.unpin") : t("lib.pin")}
                aria-label={item.pinned ? t("lib.unpin") : t("lib.pin")}
                onClick={() => void handleTogglePin()}
              >
                <PinIcon size={14} />
              </button>
            </>
          )}

          {!compact && <CanvasShare {...shareTarget} disabled={!activeContent.trim()} />}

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
            tagCount={item.tags.length}
            embedded={Boolean(embedded)}
            compact={compact}
            shareTarget={shareTarget}
            diff={viewMode === "diff"}
            onToggleDiff={prevVersionMeta ? toggleDiff : undefined}
            onOpenFullLibrary={embedded && (() => embedded.onOpenFullLibrary(item.id))}
            onEditInChat={() => openInNewChat(item.id)}
            onCopyLink={() => copyLink(shownTitle)}
            onTogglePin={() => void handleTogglePin()}
            onSelectVersion={(v) => void handleSelectVersion(v)}
            onOpenTags={() => setTagsModalOpen(true)}
            onAddSubpage={onAddSubpage}
            onMoveItem={onMoveItem}
            onRequestDelete={() => setConfirmDelete(true)}
          />

          {embedded && (
            <button type="button" className="insp-icon lib-desktop-only" title={t("common.close")} aria-label={t("common.close")} onClick={embedded.onClose}>
              <XIcon size={15} />
            </button>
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
            onChange={(next) => edit({ content: next })}
            onSave={() => void flush()}
            onQuoteSelection={embedded?.onQuote ? (sel) => quote(sel.text, sel) : undefined}
            onSuggestSelection={embedded?.onAsk ? (sel) => setSuggestedSelection(sel) : undefined}
            onCopyLinkSelection={(sel) => copyLink(linkLabel(sel.text) || shownTitle, { lineStart: sel.startLine, lineEnd: sel.endLine })}
          />
        ) : viewMode === "diff" && prevVersionMeta ? (
          prevDiff?.version === prevVersionMeta.version ? (
            <div className="lib-arrive">
              <CanvasDiffView
                diffLines={diffLines}
                kind={item.kind}
                prevVersion={prevVersionMeta.version}
                currVersion={activeVersionNum}
              />
            </div>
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
              onQuote={embedded?.onQuote ? (sel) => quote(sel) : undefined}
              onSuggestEdit={embedded?.onAsk ? (text) => setSuggestedSelection({ text }) : undefined}
            />
          </div>
        ) : !frame ? (
          <div className="lib-empty">
            <Spinner size={16} />
          </div>
        ) : (
          <iframe
            key={frame.key}
            ref={iframeRef}
            className={`lib-iframe ${item.kind === "html" ? "" : "lib-arrive"}`}
            sandbox="allow-scripts"
            title={item.title}
            srcDoc={frame.srcdoc}
          />
        )}

        <AnimatePresence>
          {suggestedSelection && embedded?.onAsk && (
            <AnnotatePopover
              key="suggest"
              title={t("canvas.suggestTitle")}
              target={`${t("canvas.suggestTitle")}${suggestRange}`}
              hint={suggestedSelection.text}
              quote={suggestedSelection.text}
              placeholder={t("canvas.suggestPlaceholder")}
              onSubmit={handleSubmitSuggestion}
              onClose={() => setSuggestedSelection(null)}
            />
          )}
        </AnimatePresence>
      </div>

      <AnimatePresence>
        {tagsModalOpen && (
          <LibraryTagsModal
            key="tags-modal"
            initialTags={item.tags}
            onSave={handleSaveTags}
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
