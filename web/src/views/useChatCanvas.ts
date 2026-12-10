/** Canvas pane state for a chat: documents derived from the transcript, ad-hoc previews (code
 * blocks, workspace files), auto-open while a canvas streams, and the phone Back-button flow. */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { errorText, sessions } from "../api";
import type { RawMessage, ToolResult } from "../api/types";
import type { OpenCodeCanvasArgs } from "../components/canvas/context";
import { deriveCanvases, inferCanvasKindFromPath, type AdhocCanvas } from "../components/canvas/model";
import type { LiveStep } from "../hooks/useSessionStream";
import { parsePartialJson } from "../widgets/partialJson";

interface CanvasDetail {
  raw: RawMessage[];
  lineage: { workspace_root?: string | null; worktree?: { path: string } | null };
}

export function useChatCanvas({
  id,
  detail,
  steps,
  isPhone,
  isTablet,
  toast,
  setInspector,
  setWorkbenchMode,
}: {
  id: string;
  detail: CanvasDetail | null | undefined;
  steps: LiveStep[];
  isPhone: boolean;
  isTablet: boolean;
  toast: (message: string, kind?: "error") => void;
  setInspector: (open: boolean) => void;
  setWorkbenchMode: (mode: null) => void;
}) {
  const [canvasOpen, setCanvasOpen] = useState(false);
  const [canvasMaximized, setCanvasMaximized] = useState(false);
  const [canvasHintDocId, setCanvasHintDocId] = useState<string | null>(null);
  const [activeCanvasId, setActiveCanvasId] = useState<string | null>(null);
  const [activeCanvasVersion, setActiveCanvasVersion] = useState<number | null>(null);
  const [adhocCanvas, setAdhocCanvas] = useState<AdhocCanvas | null>(null);
  const pushedCanvasHistoryRef = useRef(false);

  useEffect(() => {
    if (!isTablet || !canvasOpen) setCanvasMaximized(false);
  }, [isTablet, canvasOpen]);

  // Integrate phone full-screen Canvas with browser Back button/gesture.
  useEffect(() => {
    if (isPhone && canvasOpen && !pushedCanvasHistoryRef.current) {
      window.history.pushState({ oortCanvas: true }, "");
      pushedCanvasHistoryRef.current = true;
    }
  }, [isPhone, canvasOpen]);

  useEffect(() => {
    const onPopState = () => {
      if (pushedCanvasHistoryRef.current) {
        pushedCanvasHistoryRef.current = false;
        setCanvasOpen(false);
      }
    };
    window.addEventListener("popstate", onPopState);
    return () => window.removeEventListener("popstate", onPopState);
  }, []);

  const closeCanvas = useCallback(() => {
    setCanvasOpen(false);
    if (pushedCanvasHistoryRef.current) {
      pushedCanvasHistoryRef.current = false;
      window.history.back();
    }
  }, []);

  const toolResults = useMemo(() => {
    const m = new Map<string, ToolResult>();
    for (const msg of detail?.raw ?? []) {
      for (const p of msg.content) {
        if (p.kind === "tool_result") m.set(p.tool_call_id, p);
      }
    }
    return m;
  }, [detail?.raw]);

  const canvases = useMemo(
    () => (detail ? deriveCanvases(detail.raw, steps, toolResults, parsePartialJson) : []),
    [detail, steps, toolResults],
  );

  // Auto-open Canvas on desktop/tablet when streaming starts; on phones show a non-intrusive pill instead.
  const seenStreamingCallRef = useRef<string | null>(null);
  useEffect(() => {
    for (const doc of canvases) {
      const latest = doc.versions[doc.versions.length - 1];
      if (latest?.streaming && seenStreamingCallRef.current !== latest.callId) {
        seenStreamingCallRef.current = latest.callId;
        setAdhocCanvas(null);
        setActiveCanvasId(doc.id);
        setActiveCanvasVersion(null);
        if (isPhone) {
          setCanvasHintDocId(doc.id);
        } else {
          setInspector(false);
          setCanvasOpen(true);
        }
        break;
      }
    }
  }, [canvases, isPhone, setInspector]);

  const openCanvasDoc = useCallback((docId: string, version?: number) => {
    setAdhocCanvas(null);
    setActiveCanvasId(docId);
    setActiveCanvasVersion(version ?? null);
    setCanvasHintDocId(null);
    setInspector(false);
    setCanvasOpen(true);
  }, [setInspector]);

  const openCodeInCanvas = useCallback(
    ({ kind, content, title: customTitle }: OpenCodeCanvasArgs) => {
      setAdhocCanvas({
        source: "codeblock",
        id: `snippet-${kind}`,
        title: customTitle ?? `${kind.toUpperCase()} preview`,
        kind,
        content,
      });
      setInspector(false);
      setWorkbenchMode(null);
      setCanvasOpen(true);
    },
    [setInspector, setWorkbenchMode],
  );

  const openWorkspaceFileInCanvas = useCallback(
    async (filePath: string) => {
      const kind = inferCanvasKindFromPath(filePath);
      if (!kind) return;
      try {
        const res = await sessions.readWorkspaceFile(id, filePath);
        const name = filePath.split("/").pop() || filePath;
        setAdhocCanvas({
          source: "workspace",
          id: name.replace(/\.[^.]+$/, "") || "workspace-file",
          title: filePath,
          kind,
          content: res.content,
          path: filePath,
        });
        setInspector(false);
        setCanvasOpen(true);
      } catch (e) {
        toast(errorText(e), "error");
      }
    },
    [id, toast, setInspector],
  );

  // A tool call location (#126): absolute paths inside the workspace open relative to it.
  const workspaceRootForFiles = detail?.lineage.worktree?.path ?? detail?.lineage.workspace_root ?? null;
  const openLocation = useCallback(
    (path: string) => {
      const root = workspaceRootForFiles?.replace(/\/+$/, "");
      const rel = root && path.startsWith(`${root}/`) ? path.slice(root.length + 1) : path;
      void openWorkspaceFileInCanvas(rel);
    },
    [workspaceRootForFiles, openWorkspaceFileInCanvas],
  );

  return {
    canvasOpen,
    setCanvasOpen,
    canvasMaximized,
    setCanvasMaximized,
    canvasHintDocId,
    setCanvasHintDocId,
    activeCanvasId,
    activeCanvasVersion,
    adhocCanvas,
    canvases,
    closeCanvas,
    openCanvasDoc,
    openCodeInCanvas,
    openWorkspaceFileInCanvas,
    openLocation,
  };
}
