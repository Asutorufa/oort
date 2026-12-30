/** Canvas pane state for a chat: documents derived from the transcript, ad-hoc previews (code
 * blocks, workspace files), auto-open while a canvas streams, and the phone Back-button flow. */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { errorText, sessions } from "../api";
import type { CanvasDocumentSummary, RawMessage, ToolResult } from "../api/types";
import type { OpenCodeCanvasArgs } from "../components/canvas/context";
import { deriveCanvases, inferCanvasKindFromPath, type AdhocCanvas } from "../components/canvas/model";
import { useCanvasContent } from "../components/canvas/useCanvasContent";
import type { LiveStep } from "../hooks/useSessionStream";
import { parsePartialJson } from "../widgets/partialJson";

interface CanvasDetail {
  raw: RawMessage[];
  canvases?: CanvasDocumentSummary[];
  lineage: { workspace_root?: string | null; project_id?: string | null; worktree?: { path: string } | null };
}

export interface WorkbenchFileRequest {
  root?: string;
  path: string;
  line?: number;
  seq: number;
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
  setWorkbenchMode: (mode: "files" | null) => void;
}) {
  const [canvasOpen, setCanvasOpen] = useState(false);
  const [canvasMaximized, setCanvasMaximized] = useState(false);
  const [canvasHintDocId, setCanvasHintDocId] = useState<string | null>(null);
  const [activeCanvasId, setActiveCanvasId] = useState<string | null>(null);
  const [activeCanvasVersion, setActiveCanvasVersion] = useState<number | null>(null);
  const [adhocCanvas, setAdhocCanvas] = useState<AdhocCanvas | null>(null);
  const [workbenchFileRequest, setWorkbenchFileRequest] = useState<WorkbenchFileRequest | null>(null);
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

  const canvasContent = useCanvasContent(id);

  const canvases = useMemo(
    () =>
      detail
        ? deriveCanvases(detail.raw, steps, toolResults, parsePartialJson, detail.canvases, canvasContent.cache)
        : [],
    [detail, steps, toolResults, canvasContent.cache],
  );

  // If a streaming patch targets an older canvas whose previous version sits outside `detail.raw`,
  // fetch that base version immediately so the live preview patches against real content.
  useEffect(() => {
    for (const doc of canvases) {
      const latest = doc.versions[doc.versions.length - 1];
      if (latest?.streaming && latest.patched && doc.versions.length >= 2) {
        const prev = doc.versions[doc.versions.length - 2];
        if (!prev.contentLoaded && !prev.live) {
          canvasContent.ensure(doc.id, prev.version, prev.callId);
        }
      }
    }
  }, [canvases, canvasContent]);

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

  // A tool call location (#126) or Markdown local file link: absolute paths inside the workspace
  // open relative to it in the Workbench (with optional line jump).
  const workspaceRootForFiles = detail?.lineage.worktree?.path ?? detail?.lineage.workspace_root ?? null;
  const hasWorkbench = Boolean(detail?.lineage.workspace_root || detail?.lineage.project_id);
  const openLocation = useCallback(
    (path: string, line?: number): boolean => {
      const normalized = path.replace(/\\/g, "/");
      const root = workspaceRootForFiles?.replace(/\\/g, "/").replace(/\/+$/, "");
      const isAbs = normalized.startsWith("/") || /^[A-Za-z]:\//.test(normalized);
      let rel: string;
      if (isAbs) {
        if (!root || !normalized.startsWith(`${root}/`)) return false;
        rel = normalized.slice(root.length + 1);
      } else {
        rel = normalized.replace(/^\.\//, "");
      }
      if (!rel) return false;
      if (hasWorkbench) {
        setInspector(false);
        setCanvasOpen(false);
        setWorkbenchMode("files");
        setWorkbenchFileRequest((prev) => ({ path: rel, line, seq: (prev?.seq ?? 0) + 1 }));
        return true;
      }
      if (inferCanvasKindFromPath(rel)) {
        void openWorkspaceFileInCanvas(rel);
        return true;
      }
      return false;
    },
    [workspaceRootForFiles, hasWorkbench, setInspector, setWorkbenchMode, openWorkspaceFileInCanvas],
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
    canvasContent,
    closeCanvas,
    openCanvasDoc,
    openCodeInCanvas,
    openWorkspaceFileInCanvas,
    openLocation,
    workbenchFileRequest,
  };
}
