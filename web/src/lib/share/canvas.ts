/** Pictures of canvases (#305): what the server cleaned, drawn here. */
import { share, type CanvasShareKind, type CanvasSnapshot, type ShareSource } from "../../api/share";
import { buildCanvasSrcdoc } from "../../components/canvas/srcdoc";
import { currentLook, token, type Mode, type ThemeName } from "../../theme/ThemeProvider";
import { capturePage, captureSharedPage, rasterize, SETTLE_MS, shareTokens, standaloneSvg, svgBase64Url, svgDataUrl, svgSize, type Picture } from "./capture";
import { drawDiagram } from "./diagram";
import { mermaidSources } from "./sources";

export type CanvasSource = Extract<ShareSource, { type: "canvas" | "inline" }>;

/** The cleaned canvas as an SVG, if that is what it is. */
export async function canvasSvg(c: CanvasSnapshot, mode: Mode, theme?: ThemeName): Promise<string | null> {
  if (c.kind === "svg") return standaloneSvg(c.content, shareTokens(mode, theme));
  if (c.kind !== "mermaid") return null;
  const svg = await drawDiagram(c.content, mode, theme);
  if (!svg) throw new Error("Mermaid");
  return svg;
}

/**
 * Draws every unique Mermaid block inside Markdown as a base64 SVG data URL map. One with a mistake
 * is empty, so that the server does not try it again.
 */
async function drawMarkdownDiagrams(markdown: string, mode: Mode, theme?: ThemeName): Promise<Record<string, string>> {
  const unique = [...new Set(mermaidSources(markdown))];
  const diagrams: Record<string, string> = {};
  for (const code of unique) {
    const svg = await drawDiagram(code, mode, theme);
    diagrams[code] = svg ? svgBase64Url(svg) : "";
  }
  return diagrams;
}

/** Draws the version `source` names, cleaned, on a page `width` wide. */
export async function drawCanvas(source: CanvasSource, mode: Mode, width: number, theme?: ThemeName): Promise<Picture> {
  const themed = { ...source, look: currentLook(mode, theme) };
  const c = await share.canvas(themed);
  const svg = await canvasSvg(c, mode, theme);
  if (svg) return rasterize(svgDataUrl(svg), svgSize(svg), token("--bg-canvas", mode, theme));
  if (c.kind === "markdown") {
    const diagrams = await drawMarkdownDiagrams(c.content, mode, theme);
    const full = Object.keys(diagrams).length ? { ...themed, diagrams } : themed;
    const html = await share.html(full);
    return captureSharedPage(html, width);
  }
  const html = buildCanvasSrcdoc({
    kind: c.kind,
    content: c.content,
    mode,
    tokens: shareTokens(mode, theme),
    initialState: null,
  });
  return capturePage(html, { width, height: c.kind === "html" ? Math.round(width * 0.625) : 120, settle: SETTLE_MS, background: token("--bg-canvas", mode, theme) });
}

/** With the picture only a browser can draw: what the server needs to make a page or a link. */
export async function withDiagram(source: CanvasSource, kind: CanvasShareKind, mode: Mode, theme?: ThemeName): Promise<CanvasSource> {
  const themed = { ...source, look: currentLook(mode, theme) };
  if (kind === "mermaid") {
    const svg = await drawDiagram((await share.canvas(themed)).content, mode, theme);
    return { ...themed, image: svg ? svgBase64Url(svg) : "" };
  }
  if (kind === "markdown") {
    const snap = await share.canvas(themed);
    const diagrams = await drawMarkdownDiagrams(snap.content, mode, theme);
    return Object.keys(diagrams).length ? { ...themed, diagrams } : themed;
  }
  return themed;
}
