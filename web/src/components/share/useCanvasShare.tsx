import type { ReactNode } from "react";
import { share, type CanvasShareKind } from "../../api/share";
import { LinkIcon } from "../../brand/AppIcons";
import { CopyIcon, DownloadIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { isPrivateSession } from "../../lib/privateChat";
import { canvasSvg, drawCanvas, withDiagram, type CanvasSource } from "../../lib/share/canvas";
import { saveText } from "../../lib/share/save";
import { fileStem } from "../../lib/share/sources";
import { currentLook, useTheme } from "../../theme/ThemeProvider";
import { openShare } from "./events";
import { useShareActions } from "./useShareActions";

export interface CanvasShareTarget {
  sessionId: string;
  canvasId: string;
  version: number | null;
  /** Opened from a code block or a file: the server has no canvas of that id. */
  inline: boolean;
  kind: CanvasShareKind;
  title: string;
  content: string;
}

export interface CanvasShareAction {
  icon: ReactNode;
  label: string;
  run: () => unknown;
}

/** Pictures, files and links of the version that is shown, for a menu that outlives its rows. */
export function useCanvasShare({ sessionId, canvasId, version, inline, kind, title, content }: CanvasShareTarget) {
  const t = useT();
  const { mode, theme } = useTheme();
  const { busy, run, copyPng, savePng, copyHtml } = useShareActions();
  const stem = fileStem(title, "canvas");
  const source: CanvasSource = inline ? { type: "inline", session_id: sessionId || undefined, title, kind, content } : { type: "canvas", session_id: sessionId, canvas_id: canvasId, version: version ?? undefined };
  // A page is drawn as wide as a desktop shows it, text in a column that is easy to read.
  const draw = () => drawCanvas(source, mode, kind === "html" ? 1200 : 820, theme);
  const html = async () => share.html(await withDiagram(source, kind, mode, theme));

  const copy = <CopyIcon size={14} />;
  const save = <DownloadIcon size={14} />;
  const actions: CanvasShareAction[] = [
    { icon: copy, label: t("share.copyPng"), run: () => copyPng(draw, `${stem}.png`) },
    { icon: save, label: t("share.png"), run: () => savePng(draw, `${stem}.png`) },
  ];
  if (kind === "svg" || kind === "mermaid")
    actions.push({
      icon: save,
      label: t("share.svg"),
      run: () =>
        run("svg", async () => {
          const svg = await canvasSvg(await share.canvas({ ...source, look: currentLook(mode, theme) }), mode, theme);
          if (svg) saveText(svg, `${stem}.svg`, "image/svg+xml");
        }),
    });
  actions.push(
    { icon: copy, label: t("share.copyHtml"), run: () => copyHtml(html) },
    { icon: save, label: t("share.html"), run: () => run("html", async () => saveText(await html(), `${stem}.html`, "text/html")) },
  );
  if (kind === "markdown") actions.push({ icon: save, label: t("share.md"), run: () => run("md", async () => saveText((await share.canvas(source)).content, `${stem}.md`, "text/markdown")) });
  if (!isPrivateSession(sessionId))
    actions.push({
      icon: <LinkIcon size={14} />,
      label: `${t("share.link")}…`,
      run: () => 
        run("link", async () => {
          openShare({ type: "link", title, source: await withDiagram(source, kind, mode, theme) });
        }),
    });
  return { busy: busy !== null, actions };
}
