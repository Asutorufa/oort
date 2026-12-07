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
import { useToast } from "../components/common/Toast";

const OfficePreviewPane = lazy(() => import("../components/attachments/office/OfficePreviewPane"));

export interface ChatSidePanesProps {
  id: string;
  detail: SessionDetail;
  live: Live;
  log: LogEntry[];
  conn: ConnState;
  busy: boolean;
  hasWorkspace: boolean;
  isTablet: boolean;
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
}

export function ChatSidePanes({
  id,
  detail,
  live,
  log,
  conn,
  busy,
  hasWorkspace,
  isTablet,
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
}: ChatSidePanesProps) {
  const t = useT();
  const toast = useToast();

  return (
    <>
      <AnimatePresence initial={false}>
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
        {inspector && (
          // The frame's width moves; the card inside keeps its own, so tables never reflow.
          <motion.aside
            key="inspector"
            className="inspector-wrap"
            aria-label={trace ? t("trace.title") : t("insp.title")}
            initial={{ width: 0, opacity: 0 }}
            animate={{ width: "auto", opacity: 1 }}
            exit={{ width: 0, opacity: 0 }}
            transition={reduced ? { duration: 0 } : unfold}
          >
            <Inspector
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
                setTrace(null);
              }}
            />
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
