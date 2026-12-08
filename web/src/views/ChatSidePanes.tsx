import { AnimatePresence, motion } from "motion/react";
import { lazy, Suspense } from "react";
import { unfold } from "../lib/motion";
import { useT } from "../i18n";
import { errorText, sessions } from "../api";
import type { SessionDetail, TurnUsage } from "../api/types";
import type { ConnState, Live, LogEntry } from "../hooks/useSessionStream";
import { Inspector } from "../components/chat/Inspector";
import { SessionTurnInspector } from "../components/chat/TurnInspector";
import { SelectionPopover, type SelectionHandlers } from "../components/chat/SelectionActions";
import { SideAskCard } from "../components/chat/SideAskCard";
import type { Selected } from "../lib/selectionMarkdown";
import { CanvasPane } from "../components/canvas/CanvasPane";
import type { AdhocCanvas, CanvasDocument } from "../components/canvas/model";
import type { Delivered } from "../components/attachments/deliverables";
import type { WorkbenchMode } from "../components/workspace/workbench/WorkspaceWorkbenchPane";
import { useToast } from "../components/common/Toast";

const OfficePreviewPane = lazy(() => import("../components/attachments/office/OfficePreviewPane"));
const WorkspaceWorkbenchPane = lazy(() =>
  import("../components/workspace/workbench/WorkspaceWorkbenchPane").then((m) => ({ default: m.WorkspaceWorkbenchPane })),
);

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
  activeCanvasId: string | null;
  activeCanvasVersion: number | null;
  adhocCanvas: AdhocCanvas | null;
  openCanvasDoc: (docId: string, version?: number) => void;
  openWorkspaceFileInCanvas: (path: string) => Promise<void>;
  closeCanvas: () => void;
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
  activeCanvasId,
  activeCanvasVersion,
  adhocCanvas,
  openCanvasDoc,
  openWorkspaceFileInCanvas,
  closeCanvas,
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
        {workbenchMode && hasWorkbench && !canvasOpen && (
          <motion.aside
            key="workbench"
            className={`canvas-wrap workbench-wrap ${workbenchMaximized ? "workbench-maximized" : ""}`}
            aria-label={t("wb.title")}
            initial={{ width: 0, opacity: 0 }}
            animate={{ width: isPhone || workbenchMaximized ? "100%" : `${canvasWidthPct}%`, opacity: 1 }}
            exit={{ width: 0, opacity: 0 }}
            transition={reduced || resizingCanvas ? { duration: 0 } : unfold}
          >
            {!isPhone && !workbenchMaximized && (
              <div
                className={`canvas-resize-handle ${resizingCanvas ? "dragging" : ""}`}
                onPointerDown={startCanvasResize}
                role="separator"
                aria-orientation="vertical"
              />
            )}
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
                onSwitchTerminal={() => {
                  setWorkbenchMode(null);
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
                worktreeActive={!!detail.lineage.worktree}
                busySession={busy}
                onWorktreeChanged={onWorktreeChanged}
              />
            </Suspense>
          </motion.aside>
        )}
        {canvasOpen && !inspector && (canvases.length > 0 || adhocCanvas) && (
          <motion.aside
            key="canvas"
            className={`canvas-wrap ${isTablet && canvasMaximized ? "maximized" : ""}`}
            aria-label={t("canvas.title")}
            initial={{ width: 0, opacity: 0 }}
            animate={{ width: isTablet && canvasMaximized ? "100%" : `${canvasWidthPct}%`, opacity: 1 }}
            exit={{ width: 0, opacity: 0 }}
            transition={reduced || resizingCanvas ? { duration: 0 } : unfold}
          >
            <div
              className={`canvas-resize-handle ${resizingCanvas ? "dragging" : ""}`}
              onPointerDown={startCanvasResize}
              role="separator"
              aria-orientation="vertical"
            />
            <CanvasPane
              sessionId={id}
              hasWorkspace={hasWorkspace}
              canvases={canvases}
              activeId={activeCanvasId}
              activeVersion={activeCanvasVersion}
              adhoc={adhocCanvas}
              onSelectCanvas={openCanvasDoc}
              onReloadWorkspaceFile={openWorkspaceFileInCanvas}
              onAsk={(prompt) => send({ type: "steer", text: prompt })}
              onClose={closeCanvas}
              maximized={isTablet && canvasMaximized}
              onToggleMaximize={isTablet ? () => setCanvasMaximized((m) => !m) : undefined}
            />
          </motion.aside>
        )}
        {officeFile && !canvasOpen && !inspector && (
          <motion.aside
            key="office"
            className="canvas-wrap office-wrap"
            aria-label={officeFile.filename}
            initial={{ width: 0, opacity: 0 }}
            animate={{ width: `${canvasWidthPct}%`, opacity: 1 }}
            exit={{ width: 0, opacity: 0 }}
            transition={reduced || resizingCanvas ? { duration: 0 } : unfold}
          >
            <div
              className={`canvas-resize-handle ${resizingCanvas ? "dragging" : ""}`}
              onPointerDown={startCanvasResize}
              role="separator"
              aria-orientation="vertical"
            />
            <Suspense fallback={null}>
              {/* Keyed so that another file starts from its own loading state. */}
              <OfficePreviewPane key={officeFile.attachment_id} file={officeFile} onClose={closeOfficePreview} />
            </Suspense>
          </motion.aside>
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
