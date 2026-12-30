import { AnimatePresence, motion } from "motion/react";
import { lazy, Suspense, type ReactNode } from "react";
import { unfold } from "../lib/motion";
import { useT } from "../i18n";
import { errorText, sessions, type LibraryItemDetail, type LibraryTree } from "../api";
import { navigate } from "../hooks/useHashRoute";
import type { HookRun } from "../api/plugins";
import type { SessionDetail, TurnUsage } from "../api/types";
import type { ConnState, Live, LogEntry } from "../hooks/useSessionStream";
import { Inspector } from "../components/chat/Inspector";
import { SessionTurnInspector } from "../components/chat/TurnInspector";
import { SelectionPopover, type SelectionHandlers } from "../components/chat/SelectionActions";
import { SideAskCard } from "../components/chat/SideAskCard";
import type { Selected } from "../lib/selectionMarkdown";
import { PluginUiPane } from "../components/chat/plugins/PluginUiPane";
import type { RenderedCall } from "../components/chat/plugins/context";
import { CanvasPane } from "../components/canvas/CanvasPane";
import type { AdhocCanvas, CanvasDocument } from "../components/canvas/model";
import type { CanvasContentLoader } from "../components/canvas/useCanvasContent";
import type { Delivered } from "../components/attachments/deliverables";
import type { WorkbenchMode } from "../components/workspace/workbench/WorkspaceWorkbenchPane";
import { useToast } from "../components/common/Toast";
import { LibraryStage } from "./library/LibraryStage";
import type { LibraryScrollTarget } from "./library/LibraryLinkContext";

const OfficePreviewPane = lazy(() => import("../components/attachments/office/OfficePreviewPane"));
const WorkspaceWorkbenchPane = lazy(() =>
  import("../components/workspace/workbench/WorkspaceWorkbenchPane").then((m) => ({ default: m.WorkspaceWorkbenchPane })),
);

/** Shared floating right-side pane frame with a unified vertical resize handle. */
function ResizableSidePane({
  className,
  ariaLabel,
  fullWidth,
  hideHandle,
  widthPct,
  widthPx,
  resizing,
  reduced,
  onStartResize,
  children,
}: {
  className?: string;
  ariaLabel: string;
  fullWidth: boolean;
  hideHandle: boolean;
  widthPct: number;
  /** A fixed width instead. */
  widthPx?: number;
  resizing: boolean;
  reduced: boolean | null;
  onStartResize: (e: React.PointerEvent<HTMLDivElement>) => void;
  children: ReactNode;
}) {
  return (
    <motion.aside
      className={className ? `canvas-wrap ${className}` : "canvas-wrap"}
      aria-label={ariaLabel}
      initial={{ width: 0, opacity: 0 }}
      animate={{ width: fullWidth ? "100%" : (widthPx ?? `${widthPct}%`), opacity: 1 }}
      exit={{ width: 0, opacity: 0 }}
      transition={reduced || resizing ? { duration: 0 } : unfold}
    >
      {!hideHandle && (
        <div
          className={`canvas-resize-handle ${resizing ? "dragging" : ""}`}
          onPointerDown={onStartResize}
          role="separator"
          aria-orientation="vertical"
        />
      )}
      {children}
    </motion.aside>
  );
}

export interface ChatSidePanesProps {
  id: string;
  detail: SessionDetail;
  live: Live;
  log: LogEntry[];
  conn: ConnState;
  busy: boolean;
  hasWorkspace: boolean;
  isPhone: boolean;
  isTablet: boolean;
  canTerminal: boolean;
  workbenchMode: WorkbenchMode | null;
  setWorkbenchMode: (mode: WorkbenchMode | null) => void;
  workbenchMaximized: boolean;
  setWorkbenchMaximized: React.Dispatch<React.SetStateAction<boolean>>;
  changesCount: number;
  setChangesCount: (n: number) => void;
  workbenchFileRequest?: { root?: string; path: string; line?: number; seq: number } | null;
  terminalContent?: ReactNode;
  openTerminal: () => void;
  reduced: boolean | null;
  touch: boolean;
  takesInput: boolean;
  canvasOpen: boolean;
  canvasMaximized: boolean;
  setCanvasMaximized: React.Dispatch<React.SetStateAction<boolean>>;
  canvasWidthPct: number;
  resizingCanvas: boolean;
  startCanvasResize: (e: React.PointerEvent<HTMLDivElement>) => void;
  canvases: CanvasDocument[];
  canvasContent: CanvasContentLoader;
  activeCanvasId: string | null;
  activeCanvasVersion: number | null;
  adhocCanvas: AdhocCanvas | null;
  openCanvasDoc: (docId: string, version?: number) => void;
  openWorkspaceFileInCanvas: (path: string) => Promise<void>;
  closeCanvas: () => void;
  libraryOpen: boolean;
  libraryMaximized: boolean;
  setLibraryMaximized: React.Dispatch<React.SetStateAction<boolean>>;
  libraryItem: LibraryItemDetail | null;
  libraryTree: LibraryTree | null;
  libraryScrollTarget: LibraryScrollTarget | null;
  onOpenLibraryItem: (id: string) => void;
  onNewLibraryNote: (sectionId?: string) => void;
  onLibraryUpdated: (detail: LibraryItemDetail) => void;
  onLibraryDeleted: (id: string) => void;
  onMoveLibraryItem: (id: string, sectionId: string, sectionLabel: string) => void;
  closeLibrary: () => void;
  hookRuns: HookRun[];
  pluginTarget: RenderedCall | null;
  closePluginUi: () => void;
  officeFile: Delivered | null;
  closeOfficePreview: () => void;
  inspector: boolean;
  setInspector: (v: boolean) => void;
  trace: string | null;
  setTrace: (v: string | null) => void;
  inspect: TurnUsage | null;
  setInspect: (v: TurnUsage | null) => void;
  selected: Selected | null;
  selectionHandlers: SelectionHandlers;
  side: { key: number; selected: Selected } | null;
  closeSide: () => void;
  setSide: (v: { key: number; selected: Selected } | null) => void;
  addQuote: (text: string) => void;
  continueSideAsk: (selection: string, answer: string) => Promise<void>;
  send: (req: { type: "steer"; text: string } | { type: "compact" }) => Promise<void>;
  setError: (err: string | null) => void;
  /** A worktree was merged, discarded or cleaned up from the Git pane. */
  onWorktreeChanged: () => void;
  /** "Refresh tools & prompt" (Oort's own chats only). */
  onRefreshPrefix?: () => void;
}

export function ChatSidePanes({
  id,
  detail,
  live,
  log,
  conn,
  busy,
  hasWorkspace,
  isPhone,
  isTablet,
  canTerminal,
  workbenchMode,
  setWorkbenchMode,
  workbenchMaximized,
  setWorkbenchMaximized,
  changesCount,
  setChangesCount,
  workbenchFileRequest,
  terminalContent,
  openTerminal,
  reduced,
  touch,
  takesInput,
  canvasOpen,
  canvasMaximized,
  setCanvasMaximized,
  canvasWidthPct,
  resizingCanvas,
  startCanvasResize,
  canvases,
  canvasContent,
  activeCanvasId,
  activeCanvasVersion,
  adhocCanvas,
  openCanvasDoc,
  openWorkspaceFileInCanvas,
  closeCanvas,
  libraryOpen,
  libraryMaximized,
  setLibraryMaximized,
  libraryItem,
  libraryTree,
  libraryScrollTarget,
  onOpenLibraryItem,
  onNewLibraryNote,
  onLibraryUpdated,
  onLibraryDeleted,
  onMoveLibraryItem,
  closeLibrary,
  hookRuns,
  pluginTarget,
  closePluginUi,
  officeFile,
  closeOfficePreview,
  inspector,
  setInspector,
  trace,
  setTrace,
  inspect,
  setInspect,
  selected,
  selectionHandlers,
  side,
  closeSide,
  setSide,
  addQuote,
  continueSideAsk,
  send,
  setError,
  onWorktreeChanged,
  onRefreshPrefix,
}: ChatSidePanesProps) {
  const t = useT();
  const toast = useToast();
  const hasWorkbench = hasWorkspace || !!detail.lineage.project_id;
  const inspectorNode = (
    <Inspector
      embedded={hasWorkbench}
      trace={trace}
      onCloseTrace={() => setTrace(null)}
      detail={detail}
      log={log}
      hooks={hookRuns}
      conn={conn}
      onInspect={setInspect}
      compacting={live.compacting}
      onCompact={() =>
        send({ type: "compact" })
          // While a reply is running the request waits for the next safe point.
          .then(() => busy && toast(t("cmdk.compactRequested")))
          .catch(() => {})
      }
      onStop={() => sessions.cancel(id).catch((e) => setError(errorText(e)))}
      onRefreshPrefix={onRefreshPrefix}
      onClose={() => {
        setInspector(false);
        setWorkbenchMode(null);
        setTrace(null);
      }}
    />
  );

  return (
    <>
      <AnimatePresence initial={false}>
        {workbenchMode && hasWorkbench && !canvasOpen && !libraryOpen && (
          <ResizableSidePane
            key="workbench"
            className={`workbench-wrap ${workbenchMaximized ? "workbench-maximized" : ""}`}
            ariaLabel={t("wb.title")}
            fullWidth={isPhone || workbenchMaximized}
            hideHandle={isPhone || workbenchMaximized}
            widthPct={canvasWidthPct}
            resizing={resizingCanvas}
            reduced={reduced}
            onStartResize={startCanvasResize}
          >
            <Suspense fallback={null}>
              <WorkspaceWorkbenchPane
                sessionId={id}
                mode={workbenchMode}
                onModeChange={(next) => {
                  if (next !== "inspect") setTrace(null);
                  setWorkbenchMode(next);
                }}
                refreshKey={detail.history.total_count}
                changesCount={changesCount}
                onChangesCountChange={setChangesCount}
                isPhone={isPhone}
                canTerminal={canTerminal}
                maximized={workbenchMaximized}
                onToggleMaximize={!isPhone ? () => setWorkbenchMaximized((m) => !m) : undefined}
                inspectorContent={inspectorNode}
                terminalContent={terminalContent}
                onSwitchTerminal={() => {
                  openTerminal();
                }}
                onQuoteToChat={addQuote}
                onSendToAgent={
                  takesInput
                    ? (prompt) => {
                        setWorkbenchMaximized(false);
                        void send({ type: "steer", text: prompt });
                      }
                    : undefined
                }
                onClose={() => {
                  setWorkbenchMode(null);
                  setTrace(null);
                }}
                openFileRequest={workbenchFileRequest}
                worktreeActive={!!detail.lineage.worktree}
                busySession={busy}
                onWorktreeChanged={onWorktreeChanged}
              />
            </Suspense>
          </ResizableSidePane>
        )}
        {canvasOpen && !libraryOpen && !inspector && (canvases.length > 0 || adhocCanvas) && (
          <ResizableSidePane
            key="canvas"
            className={isTablet && canvasMaximized ? "maximized" : undefined}
            ariaLabel={t("canvas.title")}
            fullWidth={isPhone || (isTablet && canvasMaximized)}
            hideHandle={isPhone || (isTablet && canvasMaximized)}
            widthPct={canvasWidthPct}
            resizing={resizingCanvas}
            reduced={reduced}
            onStartResize={startCanvasResize}
          >
            <CanvasPane
              sessionId={id}
              hasWorkspace={hasWorkspace}
              canvases={canvases}
              contentLoader={canvasContent}
              activeId={activeCanvasId}
              activeVersion={activeCanvasVersion}
              adhoc={adhocCanvas}
              onSelectCanvas={openCanvasDoc}
              onReloadWorkspaceFile={openWorkspaceFileInCanvas}
              onAsk={(prompt) => send({ type: "steer", text: prompt })}
              onQuote={takesInput ? addQuote : undefined}
              onClose={closeCanvas}
              maximized={isTablet && canvasMaximized}
              onToggleMaximize={isTablet ? () => setCanvasMaximized((m) => !m) : undefined}
            />
          </ResizableSidePane>
        )}
        {libraryOpen && !inspector && (
          <ResizableSidePane
            key="library"
            className={isTablet && libraryMaximized ? "maximized" : undefined}
            ariaLabel={t("lib.title")}
            fullWidth={isPhone || (isTablet && libraryMaximized)}
            hideHandle={isPhone || (isTablet && libraryMaximized)}
            widthPct={canvasWidthPct}
            resizing={resizingCanvas}
            reduced={reduced}
            onStartResize={startCanvasResize}
          >
            <LibraryStage
              item={libraryItem}
              tree={libraryTree}
              scrollTarget={libraryScrollTarget}
              maximized={isTablet && libraryMaximized}
              onToggleMaximize={isTablet ? () => setLibraryMaximized((m) => !m) : undefined}
              onUpdated={onLibraryUpdated}
              onDeleted={onLibraryDeleted}
              onMoveItem={onMoveLibraryItem}
              embedded={{
                onAsk: takesInput ? (prompt) => send({ type: "steer", text: prompt }) : undefined,
                onQuote: takesInput ? addQuote : undefined,
                onSelectItem: onOpenLibraryItem,
                onNewNote: onNewLibraryNote,
                onOpenFullLibrary: (itemId) => navigate("library", itemId),
                onClose: closeLibrary,
              }}
            />
          </ResizableSidePane>
        )}
        {pluginTarget && (
          <ResizableSidePane
            key="plugin-ui"
            ariaLabel={pluginTarget.renderer.entry}
            fullWidth={isPhone}
            hideHandle
            widthPct={canvasWidthPct}
            widthPx={480}
            resizing={false}
            reduced={reduced}
            onStartResize={startCanvasResize}
          >
            <PluginUiPane target={pluginTarget} onClose={closePluginUi} />
          </ResizableSidePane>
        )}
        {officeFile && !canvasOpen && !libraryOpen && !inspector && (
          <ResizableSidePane
            key="office"
            className="office-wrap"
            ariaLabel={officeFile.filename}
            fullWidth={isPhone}
            hideHandle={isPhone}
            widthPct={canvasWidthPct}
            resizing={resizingCanvas}
            reduced={reduced}
            onStartResize={startCanvasResize}
          >
            <Suspense fallback={null}>
              {/* Keyed so that another file starts from its own loading state. */}
              <OfficePreviewPane key={officeFile.attachment_id} file={officeFile} onClose={closeOfficePreview} />
            </Suspense>
          </ResizableSidePane>
        )}
        {!hasWorkbench && inspector && (
          // Standalone inspector drawer for chats without a workspace/project.
          <motion.aside
            key="inspector"
            className="inspector-wrap"
            aria-label={trace ? t("trace.title") : t("insp.title")}
            initial={{ width: 0, opacity: 0 }}
            animate={{ width: "auto", opacity: 1 }}
            exit={{ width: 0, opacity: 0 }}
            transition={reduced ? { duration: 0 } : unfold}
          >
            {inspectorNode}
          </motion.aside>
        )}
      </AnimatePresence>
      {!touch && <SelectionPopover selected={selected} {...selectionHandlers} />}
      <AnimatePresence>
        {side && (
          <SideAskCard
            key={side.key}
            sessionId={id}
            selected={side.selected}
            onClose={closeSide}
            onQuote={
              takesInput
                ? (answer) => {
                    addQuote(answer);
                    setSide(null);
                  }
                : undefined
            }
            onContinue={continueSideAsk}
          />
        )}
      </AnimatePresence>
      <AnimatePresence>
        {inspect && <SessionTurnInspector key="turn" sessionId={id} turn={inspect} held={detail.usage.per_turn} onClose={() => setInspect(null)} />}
      </AnimatePresence>
    </>
  );
}
