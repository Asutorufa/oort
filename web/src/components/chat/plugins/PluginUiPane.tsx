import { useCallback, useEffect, useRef } from "react";
import { plugins } from "../../../api/plugins";
import { XIcon } from "../../../brand/Icons";
import { useT } from "../../../i18n";
import { useTheme } from "../../../theme/ThemeProvider";
import { shownCall } from "../../../lib/toolCall";
import { rendererName, type RenderedCall } from "./context";

/** The theme a renderer gets: its own names, so that plugins do not depend on Oort's tokens. */
const THEME = { "--bg": "--bg-canvas", "--surface": "--bg-surface", "--text": "--text-primary", "--muted": "--text-muted", "--border": "--border-subtle", "--accent": "--accent", "--ok": "--ok", "--warn": "--warn", "--danger": "--danger" };

function themeColors(): Record<string, string> {
  const style = getComputedStyle(document.documentElement);
  return Object.fromEntries(Object.entries(THEME).map(([name, token]) => [name, style.getPropertyValue(token).trim()]));
}

/** The tool's own result, as JSON when it is, without what hooks put below it. */
function ownResult(content: string, appended: string[]): unknown {
  for (const text of [...appended].reverse()) if (content.endsWith(`\n\n${text}`)) content = content.slice(0, -text.length - 2);
  try {
    return JSON.parse(content);
  } catch {
    return content;
  }
}

/**
 * A plugin's own view of a tool result. Its page is foreign code: it runs in an opaque origin
 * (`allow-scripts` only, never `allow-same-origin`) under a CSP without network access, and all
 * it gets is the message sent here. The server puts it in a frame inside the page it serves, which
 * keeps it from navigating elsewhere with what it got.
 */
export function PluginUiPane({ target, onClose }: { target: RenderedCall; onClose: () => void }) {
  const t = useT();
  const { mode, theme } = useTheme();
  const frame = useRef<HTMLIFrameElement>(null);
  const { call, result, renderer, appended } = target;
  const send = useCallback(() => {
    const message = { type: "oort:render", tool: rendererName(call), arguments: shownCall(call).arguments, result: ownResult(result.content, appended), theme: themeColors() };
    const page = frame.current?.contentWindow;
    // An error page has no frame, and asking another origin for a missing one throws.
    if (!page?.length) return;
    // An opaque origin can only be addressed as `*`; the window is the frame's own.
    page[0].postMessage(message, "*");
  }, [call, result, appended]);
  // Again after the theme changed, once the new colors are in place.
  useEffect(() => {
    const raf = requestAnimationFrame(send);
    return () => cancelAnimationFrame(raf);
  }, [mode, theme, send]);
  return (
    <div className="pg-pane">
      <header>
        <span className="mono pg-pane-name" title={renderer.entry}>
          {renderer.entry}
        </span>
        <span className="mono pg-pane-chip">sandbox="allow-scripts"</span>
        <span className="spacer" />
        <button type="button" className="insp-icon" aria-label={t("common.close")} title={t("common.close")} onClick={onClose}>
          <XIcon size={16} />
        </button>
      </header>
      <iframe key={plugins.rendererUrl(renderer)} ref={frame} title={renderer.entry} src={plugins.rendererUrl(renderer)} sandbox="allow-scripts" referrerPolicy="no-referrer" onLoad={send} />
    </div>
  );
}
