import { useRef, useState, type ReactNode } from "react";
import { share, type CanvasShareKind } from "../../api/share";
import { LinkIcon } from "../../brand/AppIcons";
import { CopyIcon, DownloadIcon, ShareIcon, Spinner } from "../../brand/Icons";
import { useT } from "../../i18n";
import { canvasSvg, drawCanvas, withDiagram, type CanvasSource } from "../../lib/share/canvas";
import { saveText } from "../../lib/share/save";
import { fileStem } from "../../lib/share/sources";
import { isPrivateSession } from "../../lib/privateChat";
import { currentLook, useTheme } from "../../theme/ThemeProvider";
import { Popover } from "../ui";
import { openShare } from "./events";
import { useShareActions } from "./useShareActions";

/** The share button of the canvas pane: pictures, files and links of the version that is shown. */
export function CanvasShare({ sessionId, canvasId, version, inline, kind, title, content, disabled }: { sessionId: string; canvasId: string; version: number | null; /** Opened from a code block or a file: the server has no canvas of that id. */ inline: boolean; kind: CanvasShareKind; title: string; content: string; disabled?: boolean }) {
  const t = useT();
  const { mode, theme } = useTheme();
  const anchor = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const { busy, run, copyPng, savePng, copyHtml } = useShareActions();
  const stem = fileStem(title, "canvas");
  const source: CanvasSource = inline ? { type: "inline", session_id: sessionId || undefined, title, kind, content } : { type: "canvas", session_id: sessionId, canvas_id: canvasId, version: version ?? undefined };
  // A page is drawn as wide as a desktop shows it, text in a column that is easy to read.
  const draw = () => drawCanvas(source, mode, kind === "html" ? 1200 : 820, theme);
  const pick = (action: () => unknown) => () => {
    setOpen(false);
    void action();
  };
  const item = (icon: ReactNode, label: string, action: () => unknown) => (
    <button type="button" role="menuitem" className="menu-item" onClick={pick(action)}>
      <span className="menu-item-icon">{icon}</span>
      <span className="menu-item-label">{label}</span>
    </button>
  );

  return (
    <>
      <button ref={anchor} type="button" className={`insp-icon ${open ? "on" : ""}`} disabled={disabled || busy !== null} onClick={() => setOpen((o) => !o)} aria-haspopup="menu" aria-expanded={open} aria-label={t("share.canvas")} title={t("share.canvas")}>
        {busy ? <Spinner size={14} /> : <ShareIcon size={14} />}
      </button>
      <Popover anchor={anchor} open={open} onClose={() => setOpen(false)} placement="bottom" align="end" className="menu-pop" role="menu">
        <div className="menu-list">
          {item(<CopyIcon size={14} />, t("share.copyPng"), () => copyPng(draw, `${stem}.png`))}
          {item(<DownloadIcon size={14} />, t("share.png"), () => savePng(draw, `${stem}.png`))}
          {(kind === "svg" || kind === "mermaid") &&
            item(<DownloadIcon size={14} />, t("share.svg"), () =>
              run("svg", async () => {
                const svg = await canvasSvg(await share.canvas({ ...source, look: currentLook(mode, theme) }), mode, theme);
                if (svg) saveText(svg, `${stem}.svg`, "image/svg+xml");
              }),
            )}
          {item(<CopyIcon size={14} />, t("share.copyHtml"), () => copyHtml(async () => share.html(await withDiagram(source, kind, mode, theme))))}
          {item(<DownloadIcon size={14} />, t("share.html"), () => run("html", async () => saveText(await share.html(await withDiagram(source, kind, mode, theme)), `${stem}.html`, "text/html")))}
          {kind === "markdown" && item(<DownloadIcon size={14} />, t("share.md"), () => run("md", async () => saveText((await share.canvas(source)).content, `${stem}.md`, "text/markdown")))}
          {!isPrivateSession(sessionId) &&
            item(<LinkIcon size={14} />, `${t("share.link")}…`, () =>
              run("link", async () => {
                openShare({ type: "link", title, source: await withDiagram(source, kind, mode, theme) });
              }),
            )}
        </div>
      </Popover>
    </>
  );
}
