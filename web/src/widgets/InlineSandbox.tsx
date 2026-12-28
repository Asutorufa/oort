import { useEffect, useMemo, useRef, useState } from "react";
import { buildCanvasSrcdoc, type CanvasThemeTokens } from "../components/canvas/srcdoc";
import { useOpenInCanvas } from "../components/canvas/context";
import { useT } from "../i18n";
import { token, useTheme, type ThemeName } from "../theme/ThemeProvider";
import type { WidgetProps } from "./protocol";
import { WidgetCard } from "./WidgetCard";

const MIN_HEIGHT = 80;
const MAX_HEIGHT = 900;
const DEFAULT_HEIGHT = 240;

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

function widgetStateKey(id: string): string {
  return `oort.widget.state:${id}`;
}

function loadWidgetState(id: string): unknown {
  try {
    const raw = localStorage.getItem(widgetStateKey(id));
    return raw ? JSON.parse(raw) : null;
  } catch {
    return null;
  }
}

function saveWidgetState(id: string, data: unknown): void {
  try {
    localStorage.setItem(widgetStateKey(id), JSON.stringify(data));
  } catch {
    // ignore storage quota errors
  }
}

function clampHeight(h: number): number {
  if (!Number.isFinite(h)) return DEFAULT_HEIGHT;
  return Math.max(MIN_HEIGHT, Math.min(MAX_HEIGHT, Math.ceil(h)));
}

/**
 * Compact, auto-resizing sandboxed micro-widget (`inline_html` / `inline_svg`) sharing
 * the strict `<iframe sandbox="allow-scripts" srcdoc={...} />` runtime and `window.oort` bridge with Canvas.
 */
export function InlineSandbox({ id, spec, actions, disabled, streaming }: WidgetProps) {
  const t = useT();
  const openInCanvas = useOpenInCanvas();
  const { theme, mode } = useTheme();
  const iframeRef = useRef<HTMLIFrameElement | null>(null);

  const isSvg = spec.widget_type === "inline_svg";
  const kind = isSvg ? "svg" : "html";
  const raw = spec.data as { html?: unknown; svg?: unknown; content?: unknown; height?: unknown };
  const markup =
    typeof (isSvg ? raw.svg : raw.html) === "string"
      ? String(isSvg ? raw.svg : raw.html)
      : typeof raw.content === "string"
        ? raw.content
        : "";
  const explicitHeight = typeof raw.height === "number" && Number.isFinite(raw.height) ? clampHeight(raw.height) : null;
  const [height, setHeight] = useState<number>(explicitHeight ?? DEFAULT_HEIGHT);

  useEffect(() => {
    if (explicitHeight != null) setHeight(explicitHeight);
  }, [explicitHeight]);

  const stateId = spec.id ?? id;
  const modeRef = useRef(mode);
  modeRef.current = mode;
  const themeRef = useRef(theme);
  themeRef.current = theme;

  const srcdoc = useMemo(() => {
    if (streaming || !markup.trim()) return "";
    return buildCanvasSrcdoc({
      kind,
      content: markup,
      mode: modeRef.current,
      tokens: readThemeTokens(modeRef.current, themeRef.current),
      initialState: loadWidgetState(stateId),
      autoResize: true,
    });
  }, [streaming, kind, markup, stateId]);

  // Live theme sync without reloading the iframe (runs after ThemeProvider's useLayoutEffect).
  useEffect(() => {
    iframeRef.current?.contentWindow?.postMessage(
      { type: "oort:canvas:theme", mode, tokens: readThemeTokens(mode, theme) },
      "*",
    );
  }, [mode, theme]);

  // Listen strictly to messages from our own iframe.
  useEffect(() => {
    const onMessage = (e: MessageEvent) => {
      if (!iframeRef.current || e.source !== iframeRef.current.contentWindow) return;
      const d = e.data as Record<string, unknown> | null;
      if (!d || typeof d !== "object" || typeof d.type !== "string") return;

      if (d.type === "oort:canvas:resize" && typeof d.height === "number") {
        setHeight(clampHeight(d.height));
      } else if (d.type === "oort:canvas:ask" && !disabled) {
        const prompt = typeof d.prompt === "string" ? d.prompt.trim() : "";
        if (prompt) {
          void actions.prompt(prompt).catch(() => {});
        }
      } else if (d.type === "oort:canvas:save-state") {
        saveWidgetState(stateId, d.data);
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [stateId, actions, disabled]);

  const openCanvasBtn =
    openInCanvas && !streaming && markup.trim() ? (
      <button
        type="button"
        className="text-btn"
        title={t("canvas.openHint")}
        onClick={() => openInCanvas({ kind, content: markup, title: spec.title })}
      >
        {t("canvas.open")}
      </button>
    ) : undefined;

  return (
    <WidgetCard title={spec.title} kind={spec.widget_type} status={openCanvasBtn}>
      {streaming || !markup.trim() ? (
        <div className="widget-skeleton" role="status" aria-label={t("widget.building")}>
          <span />
          <span />
          <span />
        </div>
      ) : (
        <div className="inline-sandbox-wrap">
          <iframe
            ref={iframeRef}
            className="inline-sandbox-iframe"
            title={spec.title ?? spec.widget_type}
            sandbox="allow-scripts"
            srcDoc={srcdoc}
            style={{ height: `${height}px` }}
            onLoad={() => {
              iframeRef.current?.contentWindow?.postMessage(
                { type: "oort:canvas:theme", mode: modeRef.current, tokens: readThemeTokens(modeRef.current, themeRef.current) },
                "*",
              );
            }}
          />
        </div>
      )}
    </WidgetCard>
  );
}
