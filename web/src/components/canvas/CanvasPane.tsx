import { AnimatePresence, motion } from "motion/react";
import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { errorText, sessions } from "../../api";
import {
  AlertIcon,
  ArrowLeftIcon,
  CopyIcon,
  DownloadIcon,
  FolderIcon,
  LayersIcon,
  MaximizeIcon,
  MinimizeIcon,
  MonitorIcon,
  MoreIcon,
  PencilIcon,
  RefreshIcon,
  Spinner,
  XIcon,
} from "../../brand/Icons";
import { availableCanvasPresets, useViewport } from "../../hooks/useViewport";
import { useMermaidSvg } from "../../hooks/useMermaidSvg";
import { useT } from "../../i18n";
import { fade } from "../../lib/motion";
import { NO_AUTOFILL_PROPS } from "../../lib/noAutofill";
import type { Side } from "../../lib/pager";
import { slidePane } from "../../lib/paneSlide";
import { token, useTheme, type ThemeName } from "../../theme/ThemeProvider";
import { copyText } from "../common";
import { useToast } from "../common/Toast";
import { hashString } from "../../lib/mermaid";
import { Popover, SegmentedControl, Select } from "../ui";
import {
  canvasExtension,
  computeLineDiff,
  formatCanvasAnnotation,
  formatCanvasQuote,
  formatCanvasSelectionSuggestion,
  formatConsoleFixPrompt,
  type AdhocCanvas,
  type CanvasDocument,
  type CanvasKind,
} from "./model";
import { buildCanvasSrcdoc, type CanvasThemeTokens } from "./srcdoc";
import { loadCanvasState, saveCanvasState } from "./canvasState";
import { LiveFileNote } from "./LiveFileNote";
import { CanvasShare } from "../share/CanvasShare";
import { CanvasSaveToLibrary } from "./CanvasSaveToLibrary";
import { CanvasConsoleDrawer, type ConsoleEntry } from "./CanvasConsoleDrawer";
import type { CanvasContentLoader } from "./useCanvasContent";
import { useLiveCanvasFile } from "./useLiveCanvasFile";
import { CanvasDiffView, CanvasSourceView } from "./CanvasSourceView";
import { CanvasMarkdownView, type PickedMarkdownElement } from "./CanvasMarkdownView";

type ViewMode = "preview" | "source" | "diff";
/** As their tabs stand. */
const VIEWS: ViewMode[] = ["preview", "source", "diff"];
type ViewportPreset = "desktop" | "tablet" | "mobile";

type AnnotateTarget =
  | { kind: "element"; selector: string; snippet: string }
  | { kind: "selection"; text: string };

function readThemeTokens(mode: "light" | "dark", theme: ThemeName): CanvasThemeTokens {
  const dark = mode === "dark";
  return {
    bg: token("--bg-canvas", mode, theme) || (dark ? "#141416" : "#FFFFFF"),
    surface: token("--bg-surface", mode, theme) || (dark ? "#1A1A1D" : "#FAFAFB"),
    text: token("--text-primary", mode, theme) || (dark ? "#F4F4F5" : "#18181B"),
    textSecondary: token("--text-secondary", mode, theme) || (dark ? "#B4B4BC" : "#52525B"),
    textMuted: token("--text-muted", mode, theme) || (dark ? "#7A7A82" : "#8E8E93"),
    border: token("--border-default", mode, theme) || (dark ? "rgba(255,255,255,0.12)" : "rgba(0,0,0,0.12)"),
    accent: token("--accent", mode, theme) || (dark ? "#5FA987" : "#2F6B52"),
    ok: token("--ok", mode, theme) || (dark ? "#6FCF97" : "#1F7A4C"),
    warn: token("--warn", mode, theme) || (dark ? "#F2C94C" : "#B45309"),
    danger: token("--danger", mode, theme) || (dark ? "#F87171" : "#DC2626"),
  };
}

export interface CanvasPaneProps {
  sessionId: string;
  hasWorkspace: boolean;
  canvases: CanvasDocument[];
  contentLoader?: CanvasContentLoader;
  activeId: string | null;
  activeVersion: number | null;
  adhoc: AdhocCanvas | null;
  onSelectCanvas: (id: string, version?: number) => void;
  onReloadWorkspaceFile?: (path: string) => Promise<void>;
  onAsk: (prompt: string) => Promise<void>;
  onQuote?: (text: string) => void;
  onClose: () => void;
  /** On tablet viewports, whether Canvas is expanded to full screen instead of split view. */
  maximized?: boolean;
  onToggleMaximize?: () => void;
}

export function CanvasPane({
  sessionId,
  hasWorkspace,
  canvases,
  contentLoader,
  activeId,
  activeVersion,
  adhoc,
  onSelectCanvas,
  onReloadWorkspaceFile,
  onAsk,
  onQuote,
  onClose,
  maximized = false,
  onToggleMaximize,
}: CanvasPaneProps) {
  const t = useT();
  const toast = useToast();
  const { theme, mode } = useTheme();
  const { tier, isPhone, isTablet, isCoarse } = useViewport();
  const reactId = useId().replace(/[^a-zA-Z0-9]/g, "");
  const paneRef = useRef<HTMLDivElement | null>(null);
  const [paneWidth, setPaneWidth] = useState<number | null>(null);
  const [moreOpen, setMoreOpen] = useState(false);
  const moreBtnRef = useRef<HTMLButtonElement | null>(null);

  const activeDoc = useMemo(
    () => (adhoc ? null : canvases.find((c) => c.id === activeId) ?? canvases[canvases.length - 1] ?? null),
    [adhoc, canvases, activeId],
  );
  const currentVersionObj = useMemo(() => {
    if (!activeDoc) return null;
    if (activeVersion != null) {
      const exact = activeDoc.versions.find((v) => v.version === activeVersion);
      if (exact) return exact;
    }
    return activeDoc.versions[activeDoc.versions.length - 1] ?? null;
  }, [activeDoc, activeVersion]);

  const prevVersionObj = useMemo(() => {
    if (!activeDoc || !currentVersionObj || currentVersionObj.version <= 1) return null;
    return activeDoc.versions.find((v) => v.version === currentVersionObj.version - 1) ?? null;
  }, [activeDoc, currentVersionObj]);

  const canvasId = adhoc?.id ?? activeDoc?.id ?? "canvas";
  const title = adhoc?.title ?? currentVersionObj?.title ?? activeDoc?.title ?? t("canvas.title");
  const kind: CanvasKind = adhoc?.kind ?? currentVersionObj?.kind ?? activeDoc?.kind ?? "html";
  // `render_canvas(path=…)`: the workspace file is the source, re-read as it changes.
  const live = adhoc ? null : currentVersionObj?.live;
  const liveFile = useLiveCanvasFile(sessionId, live);
  const content = adhoc?.content ?? (live ? liveFile.content : currentVersionObj?.content) ?? "";
  const versionNum = adhoc ? null : (currentVersionObj?.version ?? null);
  const streaming = adhoc ? false : !!currentVersionObj?.streaming;
  const failedPatches = adhoc ? 0 : (currentVersionObj?.failedPatches ?? 0);

  const [view, setView] = useState<ViewMode>(streaming ? "source" : "preview");
  const needsCurrentContent =
    !adhoc && !!activeDoc && !!currentVersionObj && !live && !streaming && !currentVersionObj.contentLoaded;
  const needsPrevContent =
    !adhoc && view === "diff" && !!activeDoc && !!prevVersionObj && !prevVersionObj.live && !prevVersionObj.streaming && !prevVersionObj.contentLoaded;
  const currentLoadError =
    needsCurrentContent && currentVersionObj ? (contentLoader?.errors.get(currentVersionObj.callId) ?? null) : null;
  const prevLoadError =
    needsPrevContent && prevVersionObj ? (contentLoader?.errors.get(prevVersionObj.callId) ?? null) : null;
  const contentLoading = needsCurrentContent && !currentLoadError;
  const diffLoading = view === "diff" && (contentLoading || (needsPrevContent && !prevLoadError));
  const activeLoadError = view === "diff" ? (currentLoadError ?? prevLoadError) : currentLoadError;

  useEffect(() => {
    if (needsCurrentContent && activeDoc && currentVersionObj) {
      contentLoader?.ensure(activeDoc.id, currentVersionObj.version, currentVersionObj.callId);
    }
  }, [needsCurrentContent, activeDoc, currentVersionObj, contentLoader]);

  useEffect(() => {
    if (needsPrevContent && activeDoc && prevVersionObj) {
      contentLoader?.ensure(activeDoc.id, prevVersionObj.version, prevVersionObj.callId);
    }
  }, [needsPrevContent, activeDoc, prevVersionObj, contentLoader]);

  const retryContentLoad = useCallback(() => {
    if (!activeDoc || !contentLoader) return;
    if (currentLoadError && currentVersionObj) {
      contentLoader.ensure(activeDoc.id, currentVersionObj.version, currentVersionObj.callId, true);
    }
    if (prevLoadError && prevVersionObj) {
      contentLoader.ensure(activeDoc.id, prevVersionObj.version, prevVersionObj.callId, true);
    }
  }, [activeDoc, contentLoader, currentLoadError, currentVersionObj, prevLoadError, prevVersionObj]);
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const slideBody = useCallback((side: Side, change: () => void) => slidePane({ pane: () => bodyRef.current, side: () => side, change }), []);
  /** The way the pill goes. */
  const showView = (next: ViewMode) => {
    if (next !== view) slideBody(VIEWS.indexOf(next) > VIEWS.indexOf(view) ? "right" : "left", () => setView(next));
  };
  /** Another canvas or version: up or down, as their menus list them. */
  const showCanvas = (from: number, to: number, id: string, version?: number) => {
    const change = () => onSelectCanvas(id, version);
    // The same canvas again: back to its latest version.
    if (from === to) change();
    else slideBody(to > from ? "below" : "above", change);
  };
  const [viewport, setViewport] = useState<ViewportPreset>("desktop");
  const [pickMode, setPickMode] = useState(false);
  const [picked, setPicked] = useState<AnnotateTarget | null>(null);
  const [annotation, setAnnotation] = useState("");
  const [sendingAnnotation, setSendingAnnotation] = useState(false);

  const [logs, setLogs] = useState<ConsoleEntry[]>([]);
  const [consoleOpen, setConsoleOpen] = useState(false);
  const logSeqRef = useRef(0);

  const [copied, setCopied] = useState(false);
  const [saveOpen, setSaveOpen] = useState(false);
  const [savePath, setSavePath] = useState("");
  const [savingWorkspace, setSavingWorkspace] = useState(false);
  const [reloadingFile, setReloadingFile] = useState(false);

  const iframeRef = useRef<HTMLIFrameElement | null>(null);
  const streamPreRef = useRef<HTMLPreElement | null>(null);
  const wasStreamingRef = useRef(streaming);

  // Track pane width so viewport presets and header actions adapt to narrow split panes.
  useLayoutEffect(() => {
    const el = paneRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const update = () => setPaneWidth(Math.round(el.getBoundingClientRect().width));
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const compactActions = isPhone || (paneWidth !== null && paneWidth < (isCoarse ? 640 : 560));

  useEffect(() => {
    if (!compactActions) setMoreOpen(false);
  }, [compactActions]);

  const presets = availableCanvasPresets(tier, paneWidth);

  useEffect(() => {
    if (viewport === "tablet" && !presets.showTabletPreset) setViewport("desktop");
    if (viewport === "mobile" && !presets.showMobilePreset) setViewport("desktop");
  }, [viewport, presets.showTabletPreset, presets.showMobilePreset]);

  const clearPicked = useCallback(() => {
    setPicked(null);
    setAnnotation("");
    iframeRef.current?.contentWindow?.postMessage({ type: "oort:canvas:clear-pick" }, "*");
  }, []);

  // Auto-switch to Source while streaming, then automatically switch to Preview when done.
  useEffect(() => {
    if (streaming && !wasStreamingRef.current) {
      setView("source");
    } else if (!streaming && wasStreamingRef.current) {
      slideBody("left", () => setView("preview"));
    }
    wasStreamingRef.current = streaming;
  }, [streaming, slideBody]);

  // Keep streaming source scrolled to the latest line.
  useEffect(() => {
    if (streaming && view === "source" && streamPreRef.current) {
      streamPreRef.current.scrollTop = streamPreRef.current.scrollHeight;
    }
  }, [streaming, view, content]);

  // Reset diff view when switching to a v1 or adhoc canvas with no previous version.
  useEffect(() => {
    if (view === "diff" && !prevVersionObj) {
      setView("preview");
    }
  }, [view, prevVersionObj]);

  // Clear console and pick popover when switching canvas/version.
  useEffect(() => {
    setLogs([]);
    setPicked(null);
    setAnnotation("");
    setSaveOpen(false);
  }, [canvasId, versionNum]);

  // Default relative path for "Save to Workspace".
  useEffect(() => {
    if (adhoc?.path) {
      setSavePath(adhoc.path);
    } else {
      const slug = canvasId.replace(/[^a-zA-Z0-9._-]/g, "-").replace(/-+/g, "-") || "canvas";
      setSavePath(`${slug}.${canvasExtension(kind)}`);
    }
  }, [canvasId, kind, adhoc?.path]);

  const modeRef = useRef(mode);
  modeRef.current = mode;
  const themeRef = useRef(theme);
  themeRef.current = theme;

  const themeTokens = useMemo(() => readThemeTokens(mode, theme), [mode, theme]);

  // Compile Mermaid diagrams offline using Oort's bundled mermaid library.
  const mermaid = useMermaidSvg({
    enabled: kind === "mermaid" && !streaming && !contentLoading && !currentLoadError,
    code: content,
    mode,
    theme,
    tokens: themeTokens,
    idPrefix: `canvas_mmd_${reactId}`,
  });

  const handleMarkdownPick = useCallback((p: PickedMarkdownElement) => {
    setPicked({ kind: "element", selector: p.selector, snippet: p.snippet });
    setAnnotation("");
  }, []);

  const handleMarkdownSuggest = useCallback((text: string) => {
    setPicked({ kind: "selection", text });
    setAnnotation("");
  }, []);

  const handleMarkdownQuote = useCallback(
    (text: string) => {
      if (!onQuote) return;
      onQuote(formatCanvasQuote(canvasId, versionNum, text));
      toast(t("wb.quoteToChat"));
    },
    [onQuote, canvasId, versionNum, toast, t],
  );

  const srcdoc = useMemo(() => {
    if (streaming || contentLoading || currentLoadError || kind === "markdown") return "";
    if (kind === "mermaid" && mermaid.loading) return "";
    return buildCanvasSrcdoc({
      kind,
      content,
      mode: modeRef.current,
      tokens: readThemeTokens(modeRef.current, themeRef.current),
      initialState: loadCanvasState(sessionId, canvasId),
      mermaidSvg: mermaid.svg,
      mermaidError: mermaid.error,
    });
  }, [streaming, contentLoading, currentLoadError, kind, content, sessionId, canvasId, mermaid.loading, mermaid.svg, mermaid.error]);

  const iframeKey = useMemo(
    () => (srcdoc ? `${canvasId}-${versionNum ?? "adhoc"}-${hashString(srcdoc)}` : ""),
    [canvasId, versionNum, srcdoc],
  );

  // Sync pick mode state into the iframe.
  const syncPickMode = useCallback((enabled: boolean) => {
    iframeRef.current?.contentWindow?.postMessage({ type: "oort:canvas:pick-mode", enabled }, "*");
  }, []);

  useEffect(() => {
    syncPickMode(pickMode && view === "preview");
  }, [pickMode, view, syncPickMode]);

  // Sync theme changes into the iframe without reloading it (runs after ThemeProvider's useLayoutEffect).
  useEffect(() => {
    iframeRef.current?.contentWindow?.postMessage(
      { type: "oort:canvas:theme", mode, tokens: readThemeTokens(mode, theme) },
      "*",
    );
  }, [mode, theme]);

  // Handle postMessage bridge events strictly from our own iframe.
  useEffect(() => {
    const onMessage = (e: MessageEvent) => {
      if (!iframeRef.current || e.source !== iframeRef.current.contentWindow) return;
      const d = e.data as Record<string, unknown> | null;
      if (!d || typeof d !== "object" || typeof d.type !== "string") return;

      if (d.type === "oort:canvas:console") {
        const lvl = d.level;
        const level: ConsoleEntry["level"] =
          lvl === "error" || lvl === "warn" || lvl === "info" || lvl === "log" ? lvl : "log";
        const message = typeof d.message === "string" ? d.message : String(d.message ?? "");
        logSeqRef.current += 1;
        setLogs((prev) => [...prev.slice(-199), { id: logSeqRef.current, level, message }]);
      } else if (d.type === "oort:canvas:picked") {
        const selector = typeof d.selector === "string" ? d.selector : "element";
        const snippet = typeof d.snippet === "string" ? d.snippet : "";
        setPicked({ kind: "element", selector, snippet });
        setAnnotation("");
      } else if (d.type === "oort:canvas:ask") {
        const prompt = typeof d.prompt === "string" ? d.prompt.trim() : "";
        if (prompt) {
          void onAsk(prompt).catch(() => {});
        }
      } else if (d.type === "oort:canvas:save-state") {
        saveCanvasState(sessionId, canvasId, d.data);
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [sessionId, canvasId, onAsk]);

  const diffLines = useMemo(() => {
    if (view !== "diff" || !prevVersionObj || diffLoading || activeLoadError) return [];
    return computeLineDiff(prevVersionObj.content, content);
  }, [view, prevVersionObj, diffLoading, activeLoadError, content]);

  const errorEntries = useMemo(() => logs.filter((l) => l.level === "error"), [logs]);
  const lineCount = useMemo(() => (content ? content.split("\n").length : 0), [content]);

  const handleCopy = async () => {
    await copyText(content);
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1200);
  };

  const handleDownload = () => {
    const ext = canvasExtension(kind);
    const mime =
      kind === "html"
        ? "text/html;charset=utf-8"
        : kind === "svg"
          ? "image/svg+xml;charset=utf-8"
          : "text/plain;charset=utf-8";
    const blob = new Blob([content], { type: mime });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `${canvasId}.${ext}`;
    a.click();
    URL.revokeObjectURL(url);
  };

  const handleSaveWorkspace = async () => {
    const trimmed = savePath.trim();
    if (!trimmed || savingWorkspace) return;
    setSavingWorkspace(true);
    try {
      const res = await sessions.writeWorkspaceFile(sessionId, trimmed, content);
      toast(t("canvas.savedToWorkspace", { path: res.path }));
      setSaveOpen(false);
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setSavingWorkspace(false);
    }
  };

  const handleSubmitAnnotation = async () => {
    if (!picked || !annotation.trim() || sendingAnnotation) return;
    setSendingAnnotation(true);
    try {
      const msg =
        picked.kind === "selection"
          ? formatCanvasSelectionSuggestion(canvasId, versionNum, picked.text, annotation)
          : formatCanvasAnnotation(canvasId, versionNum, picked.selector, picked.snippet, annotation);
      await onAsk(msg);
      clearPicked();
      setPickMode(false);
    } finally {
      setSendingAnnotation(false);
    }
  };

  const handleFixWithAgent = async () => {
    if (!errorEntries.length) return;
    const msg = formatConsoleFixPrompt(canvasId, versionNum, errorEntries);
    await onAsk(msg);
  };

  const handleReloadFile = async () => {
    if (!adhoc?.path || !onReloadWorkspaceFile || reloadingFile) return;
    setReloadingFile(true);
    try {
      await onReloadWorkspaceFile(adhoc.path);
    } finally {
      setReloadingFile(false);
    }
  };

  const contentUnavailable = contentLoading || !!currentLoadError;
  const renderLoadFallback = (loading: boolean, error: string | null) =>
    loading ? (
      <div className="canvas-loading">
        <Spinner size={16} />
      </div>
    ) : error ? (
      <div className="canvas-loading canvas-load-error">
        <span>{error}</span>
        <button type="button" className="btn ghost small" onClick={retryContentLoad}>
          {t("loop.retry")}
        </button>
      </div>
    ) : null;

  const viewOptions: Array<{ value: ViewMode; label: string }> = [
    { value: "preview", label: t("canvas.viewPreview") },
    { value: "source", label: t("canvas.viewSource") },
    ...(prevVersionObj ? [{ value: "diff" as const, label: t("canvas.viewDiff") }] : []),
  ];

  const viewportWidth = viewport === "tablet" ? "768px" : viewport === "mobile" ? "390px" : "100%";

  return (
    <div ref={paneRef} className="canvas-pane">
      {/* Header row 1: title, canvas/version selector, actions, close */}
      <header className="canvas-head">
        <button
          type="button"
          className="btn ghost canvas-mobile-back"
          onClick={onClose}
          aria-label={t("common.close")}
        >
          <ArrowLeftIcon size={15} />
        </button>
        <div className="canvas-head-title">
          <LayersIcon size={14} />
          {!adhoc && canvases.length > 1 ? (
            <Select
              className="canvas-select"
              ariaLabel={t("canvas.title")}
              value={activeDoc?.id ?? ""}
              onChange={(id) => showCanvas(canvases.findIndex((c) => c.id === activeDoc?.id), canvases.findIndex((c) => c.id === id), id)}
              options={canvases.map((c) => ({ value: c.id, label: c.title }))}
            />
          ) : (
            <h3 title={title}>{title}</h3>
          )}
          <span className="canvas-kind-badge">{kind}</span>
          {adhoc && (
            <span className="canvas-meta-note">
              {adhoc.source === "workspace" ? t("canvas.localFile") : t("canvas.codeBlock")}
            </span>
          )}
          {live && <LiveFileNote state={liveFile} />}
          {!adhoc && activeDoc && activeDoc.versions.length > 1 && (
            <Select
              className="canvas-ver-select"
              ariaLabel="Version"
              align="end"
              value={String(versionNum ?? activeDoc.versions.length)}
              onChange={(v) => showCanvas(versionNum ?? activeDoc.versions.length, Number(v), activeDoc.id, Number(v))}
              options={activeDoc.versions.map((v) => ({ value: String(v.version), label: t("canvas.version", { n: v.version }) }))}
            />
          )}
          {!adhoc && activeDoc && activeDoc.versions.length === 1 && versionNum != null && (
            <span className="canvas-ver-badge">{t("canvas.version", { n: versionNum })}</span>
          )}
          {streaming && (
            <span className="canvas-stream-badge">
              <Spinner size={11} />
              {t("canvas.streamingLines", { count: lineCount })}
            </span>
          )}
        </div>

        <div className="canvas-head-right">
          <CanvasSaveToLibrary sessionId={sessionId} canvasId={canvasId} title={title} kind={kind} content={content} inline={adhoc !== null} disabled={streaming || contentLoading || !!currentLoadError || !content.trim()} />
          <CanvasShare sessionId={sessionId} canvasId={canvasId} version={versionNum} inline={adhoc !== null} kind={kind} title={title} content={content} disabled={streaming || contentLoading || !!currentLoadError || !content.trim()} />
          {!isPhone && isTablet && onToggleMaximize && (
            <button
              type="button"
              className={`insp-icon ${maximized ? "on" : ""}`}
              onClick={onToggleMaximize}
              title={maximized ? t("canvas.restore") : t("canvas.maximize")}
              aria-label={maximized ? t("canvas.restore") : t("canvas.maximize")}
            >
              {maximized ? <MinimizeIcon size={14} /> : <MaximizeIcon size={14} />}
            </button>
          )}
          {compactActions ? (
            <>
              <button
                ref={moreBtnRef}
                type="button"
                className={`insp-icon ${moreOpen ? "on" : ""}`}
                onClick={() => setMoreOpen((o) => !o)}
                aria-expanded={moreOpen}
                aria-haspopup="menu"
                aria-label={t("canvas.moreActions")}
                title={t("canvas.moreActions")}
              >
                <MoreIcon size={16} />
              </button>
              <Popover
                anchor={moreBtnRef}
                open={moreOpen}
                onClose={() => setMoreOpen(false)}
                placement="bottom"
                align="end"
                className="menu-pop"
                role="menu"
              >
                <div className="menu-list">
                  {adhoc?.source === "workspace" && adhoc.path && onReloadWorkspaceFile && (
                    <button
                      type="button"
                      role="menuitem"
                      className="menu-item"
                      disabled={reloadingFile}
                      onClick={() => {
                        setMoreOpen(false);
                        void handleReloadFile();
                      }}
                    >
                      <span className="menu-item-icon"><RefreshIcon size={14} /></span>
                      <span className="menu-item-label">{t("canvas.reloadFile")}</span>
                    </button>
                  )}
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    disabled={contentUnavailable}
                    onClick={() => {
                      setMoreOpen(false);
                      void handleCopy();
                    }}
                  >
                    <span className="menu-item-icon"><CopyIcon size={14} /></span>
                    <span className="menu-item-label">{copied ? t("common.copied") : t("common.copy")}</span>
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    disabled={contentUnavailable}
                    onClick={() => {
                      setMoreOpen(false);
                      handleDownload();
                    }}
                  >
                    <span className="menu-item-icon"><DownloadIcon size={14} /></span>
                    <span className="menu-item-label">{t("canvas.download")}</span>
                  </button>
                  {hasWorkspace && (
                    <button
                      type="button"
                      role="menuitem"
                      className="menu-item"
                      disabled={contentUnavailable}
                      onClick={() => {
                        setMoreOpen(false);
                        setSaveOpen((o) => !o);
                      }}
                    >
                      <span className="menu-item-icon"><FolderIcon size={14} /></span>
                      <span className="menu-item-label">{t("canvas.saveWorkspace")}</span>
                    </button>
                  )}
                </div>
              </Popover>
            </>
          ) : (
            <>
              {adhoc?.source === "workspace" && adhoc.path && onReloadWorkspaceFile && (
                <button
                  type="button"
                  className="insp-icon"
                  onClick={() => void handleReloadFile()}
                  disabled={reloadingFile}
                  title={t("canvas.reloadFile")}
                  aria-label={t("canvas.reloadFile")}
                >
                  <RefreshIcon size={14} />
                </button>
              )}
              <button
                type="button"
                className="insp-icon"
                disabled={contentUnavailable}
                onClick={() => void handleCopy()}
                title={copied ? t("common.copied") : t("common.copy")}
                aria-label={t("common.copy")}
              >
                <CopyIcon size={14} />
              </button>
              <button
                type="button"
                className="insp-icon"
                disabled={contentUnavailable}
                onClick={handleDownload}
                title={t("canvas.download")}
                aria-label={t("canvas.download")}
              >
                <DownloadIcon size={14} />
              </button>
              {hasWorkspace && (
                <button
                  type="button"
                  className={`insp-icon ${saveOpen ? "on" : ""}`}
                  disabled={contentUnavailable}
                  onClick={() => setSaveOpen((o) => !o)}
                  title={t("canvas.saveWorkspace")}
                  aria-label={t("canvas.saveWorkspace")}
                >
                  <FolderIcon size={14} />
                </button>
              )}
            </>
          )}
          {!isPhone && (
            <button
              type="button"
              className="insp-icon"
              onClick={onClose}
              aria-label={t("common.close")}
              title={t("common.close")}
            >
              <XIcon size={15} />
            </button>
          )}
        </div>
      </header>

      {/* Save to Workspace inline bar */}
      {saveOpen && hasWorkspace && (
        <div className="canvas-save-bar">
          <input
            type="text"
            className="canvas-save-input"
            value={savePath}
            placeholder={t("canvas.saveWorkspacePath")}
            onChange={(e) => setSavePath(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") void handleSaveWorkspace();
              if (e.key === "Escape") setSaveOpen(false);
            }}
          />
          <button
            type="button"
            className="btn primary small"
            disabled={savingWorkspace || !savePath.trim()}
            onClick={() => void handleSaveWorkspace()}
          >
            {t("canvas.saveWorkspaceConfirm")}
          </button>
          <button type="button" className="btn ghost small" onClick={() => setSaveOpen(false)}>
            {t("common.cancel")}
          </button>
        </div>
      )}

      {/* Toolbar row 2: Preview | Source | Diff, Point-to-Edit Pick, Viewport presets */}
      <div className="canvas-toolbar">
        <SegmentedControl<ViewMode>
          ariaLabel="Canvas view"
          value={view}
          onChange={showView}
          options={viewOptions}
        />

        <AnimatePresence initial={false}>
          {view === "preview" && !streaming && (
            <motion.div key="tools" className="canvas-toolbar-right" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0, pointerEvents: "none" }} transition={fade}>
              <button
                type="button"
                className={`canvas-tool-btn ${pickMode ? "on" : ""}`}
                onClick={() => {
                  setPickMode((v) => !v);
                  clearPicked();
                }}
                title={t("canvas.pickHint")}
                aria-label={t("canvas.pick")}
              >
                <PencilIcon size={12} />
                <span>{t("canvas.pick")}</span>
              </button>

              {presets.showPresets && (
                <div className="canvas-viewports" role="group" aria-label="Viewport size">
                  <button
                    type="button"
                    className={`canvas-vp-btn ${viewport === "desktop" ? "on" : ""}`}
                    onClick={() => setViewport("desktop")}
                    title={t("canvas.viewportDesktop")}
                  >
                    <MonitorIcon size={13} />
                  </button>
                  {presets.showTabletPreset && (
                    <button
                      type="button"
                      className={`canvas-vp-btn ${viewport === "tablet" ? "on" : ""}`}
                      onClick={() => setViewport("tablet")}
                      title={t("canvas.viewportTablet")}
                    >
                      768
                    </button>
                  )}
                  {presets.showMobilePreset && (
                    <button
                      type="button"
                      className={`canvas-vp-btn ${viewport === "mobile" ? "on" : ""}`}
                      onClick={() => setViewport("mobile")}
                      title={t("canvas.viewportMobile")}
                    >
                      390
                    </button>
                  )}
                </div>
              )}
            </motion.div>
          )}
        </AnimatePresence>
      </div>

      {failedPatches > 0 && (
        <div className="canvas-banner warn">
          <AlertIcon size={13} />
          <span>{t("canvas.patchWarning", { count: failedPatches })}</span>
        </div>
      )}

      {pickMode && view === "preview" && !picked && (
        <div className="canvas-banner info">
          <PencilIcon size={12} />
          <span>{t(isCoarse ? "canvas.pickActiveTouch" : "canvas.pickActive")}</span>
        </div>
      )}

      {/* Body: Preview / Source / Diff */}
      <div key={canvasId} ref={bodyRef} className="canvas-body">
        {view === "preview" && !streaming && (
          <div className={`canvas-stage ${viewport !== "desktop" ? "framed" : ""}`}>
            <div className="canvas-frame-wrap" style={{ width: viewportWidth }}>
              {renderLoadFallback(contentLoading, currentLoadError) ?? (kind === "markdown" ? (
                <CanvasMarkdownView
                  content={content}
                  pickMode={pickMode && view === "preview"}
                  hasPicked={picked?.kind === "element"}
                  isTouch={isCoarse}
                  onPick={handleMarkdownPick}
                  onQuote={onQuote ? handleMarkdownQuote : undefined}
                  onSuggestEdit={handleMarkdownSuggest}
                />
              ) : kind === "mermaid" && mermaid.loading ? (
                <div className="canvas-loading">
                  <Spinner size={16} />
                </div>
              ) : (
                <iframe
                  key={iframeKey}
                  ref={iframeRef}
                  className="canvas-iframe"
                  title={title}
                  sandbox="allow-scripts"
                  srcDoc={srcdoc}
                  onLoad={() => {
                    iframeRef.current?.contentWindow?.postMessage(
                      { type: "oort:canvas:theme", mode: modeRef.current, tokens: readThemeTokens(modeRef.current, themeRef.current) },
                      "*",
                    );
                    if (pickMode) syncPickMode(true);
                  }}
                />
              ))}
            </div>

            {picked && (
              <div
                className="canvas-annotate-popover"
                role="dialog"
                aria-label={t(picked.kind === "selection" ? "canvas.suggestTitle" : "canvas.annotateTitle")}
              >
                <div className="canvas-annotate-head">
                  <span
                    className="canvas-annotate-target"
                    title={picked.kind === "selection" ? picked.text : picked.snippet}
                  >
                    {picked.kind === "selection" ? t("canvas.suggestTitle") : picked.selector}
                  </span>
                  <button
                    type="button"
                    className="insp-icon"
                    aria-label={t("common.close")}
                    onClick={clearPicked}
                  >
                    <XIcon size={13} />
                  </button>
                </div>
                {picked.kind === "selection" ? (
                  <blockquote className="canvas-annotate-quote">{picked.text}</blockquote>
                ) : (
                  picked.snippet && <code className="canvas-annotate-snippet">{picked.snippet}</code>
                )}
                <textarea
                  autoFocus
                  {...NO_AUTOFILL_PROPS}
                  className="canvas-annotate-input"
                  rows={2}
                  value={annotation}
                  placeholder={t(picked.kind === "selection" ? "canvas.suggestPlaceholder" : "canvas.annotatePlaceholder")}
                  disabled={sendingAnnotation}
                  onChange={(e) => setAnnotation(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Escape") clearPicked();
                    if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                      e.preventDefault();
                      void handleSubmitAnnotation();
                    }
                  }}
                />
                <div className="canvas-annotate-actions">
                  <button type="button" className="btn ghost small" onClick={clearPicked}>
                    {t("common.cancel")}
                  </button>
                  <button
                    type="button"
                    className="btn primary small"
                    disabled={sendingAnnotation || !annotation.trim()}
                    onClick={() => void handleSubmitAnnotation()}
                  >
                    {t("canvas.annotateSend")}
                  </button>
                </div>
              </div>
            )}
          </div>
        )}

        {(view === "source" || streaming) &&
          ((!streaming && renderLoadFallback(contentLoading, currentLoadError)) || (
            <CanvasSourceView
              content={content}
              kind={kind}
              streaming={streaming}
              preRef={streamPreRef}
            />
          ))}

        {view === "diff" &&
          prevVersionObj &&
          (renderLoadFallback(diffLoading, activeLoadError) ?? (
            <CanvasDiffView
              diffLines={diffLines}
              kind={kind}
              prevVersion={prevVersionObj.version}
              currVersion={versionNum ?? prevVersionObj.version + 1}
            />
          ))}
      </div>

      <CanvasConsoleDrawer
        logs={logs}
        errorCount={errorEntries.length}
        open={consoleOpen}
        onToggle={() => setConsoleOpen((o) => !o)}
        onFixWithAgent={() => void handleFixWithAgent()}
        onClear={() => setLogs([])}
      />
    </div>
  );
}
