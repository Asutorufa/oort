/** Pictures of canvases (#305): what the server cleaned, drawn here. */
import { share, type CanvasShareKind, type CanvasSnapshot, type ShareSource } from "../../api/share";
import { buildCanvasSrcdoc, extractMarkdownMermaidBlocks } from "../../components/canvas/srcdoc";
import { currentLook, token, type Mode, type ThemeName } from "../../theme/ThemeProvider";
import { capturePage, rasterize, SETTLE_MS, shareTokens, standaloneSvg, svgBase64Url, svgDataUrl, svgSize, type Picture } from "./capture";
import { drawDiagram } from "./diagram";

export type CanvasSource = Extract<ShareSource, { type: "canvas" | "inline" }>;

/** The cleaned canvas as an SVG, if that is what it is. */
export async function canvasSvg(c: CanvasSnapshot, mode: Mode, theme?: ThemeName): Promise<string | null> {
  if (c.kind === "svg") return standaloneSvg(c.content, shareTokens(mode, theme));
  if (c.kind !== "mermaid") return null;
  const svg = await drawDiagram(c.content, mode, theme);
  if (!svg) throw new Error("Mermaid");
  return svg;
}

/** Draws the version `source` names, cleaned, on a page `width` wide. */
export async function drawCanvas(source: CanvasSource, mode: Mode, width: number, theme?: ThemeName): Promise<Picture> {
  const c = await share.canvas({ ...source, look: currentLook(mode, theme) });
  const svg = await canvasSvg(c, mode, theme);
  if (svg) return rasterize(svgDataUrl(svg), svgSize(svg), token("--bg-canvas", mode, theme));
  let renderMermaidBlock: ((_code: string, index: number) => string | null) | undefined;
  if (c.kind === "markdown") {
    const blocks = extractMarkdownMermaidBlocks(c.content);
    if (blocks.length) {
      const rendered = await Promise.all(blocks.map((code) => drawDiagram(code, mode, theme)));
      renderMermaidBlock = (_code, i) => rendered[i] ?? null;
    }
  }
  const html = buildCanvasSrcdoc({
    kind: c.kind,
    content: c.content,
    mode,
    tokens: shareTokens(mode, theme),
    initialState: null,
    renderMermaidBlock,
  });
  return capturePage(html, { width, height: c.kind === "html" ? Math.round(width * 0.625) : 120, settle: SETTLE_MS, background: token("--bg-canvas", mode, theme) });
}

/** With the picture only a browser can draw: what the server needs to make a page or a link. */
export async function withDiagram(source: CanvasSource, kind: CanvasShareKind, mode: Mode, theme?: ThemeName): Promise<CanvasSource> {
  const themed = { ...source, look: currentLook(mode, theme) };
  if (kind !== "mermaid") return themed;
  const svg = await drawDiagram((await share.canvas(themed)).content, mode, theme);
  return svg ? { ...themed, image: svgBase64Url(svg) } : themed;
}
