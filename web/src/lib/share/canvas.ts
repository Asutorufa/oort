/** Pictures of canvases (#305): what the server cleaned, drawn here. */
import { share, type CanvasShareKind, type CanvasSnapshot, type ShareSource } from "../../api/share";
import { buildCanvasSrcdoc } from "../../components/canvas/srcdoc";
import { currentLook, token, type Mode } from "../../theme/ThemeProvider";
import { capturePage, rasterize, SETTLE_MS, shareTokens, standaloneSvg, svgBase64Url, svgDataUrl, svgSize, type Picture } from "./capture";
import { drawDiagram } from "./diagram";

export type CanvasSource = Extract<ShareSource, { type: "canvas" | "inline" }>;

/** The cleaned canvas as an SVG, if that is what it is. */
export async function canvasSvg(c: CanvasSnapshot, mode: Mode): Promise<string | null> {
  if (c.kind === "svg") return standaloneSvg(c.content, shareTokens(mode));
  if (c.kind !== "mermaid") return null;
  const svg = await drawDiagram(c.content, mode);
  if (!svg) throw new Error("Mermaid");
  return svg;
}

/** Draws the version `source` names, cleaned, on a page `width` wide. */
export async function drawCanvas(source: CanvasSource, mode: Mode, width: number): Promise<Picture> {
  const c = await share.canvas({ ...source, look: currentLook(mode) });
  const svg = await canvasSvg(c, mode);
  if (svg) return rasterize(svgDataUrl(svg), svgSize(svg), token("--bg-canvas", mode));
  const html = buildCanvasSrcdoc({ kind: c.kind, content: c.content, mode, tokens: shareTokens(mode), initialState: null });
  return capturePage(html, { width, height: c.kind === "html" ? Math.round(width * 0.625) : 120, settle: SETTLE_MS, background: token("--bg-canvas", mode) });
}

/** With the picture only a browser can draw: what the server needs to make a page or a link. */
export async function withDiagram(source: CanvasSource, kind: CanvasShareKind, mode: Mode): Promise<CanvasSource> {
  const themed = { ...source, look: currentLook(mode) };
  if (kind !== "mermaid") return themed;
  const svg = await drawDiagram((await share.canvas(themed)).content, mode);
  return svg ? { ...themed, image: svgBase64Url(svg) } : themed;
}
