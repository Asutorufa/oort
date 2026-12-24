import type { Mode } from "../../theme/ThemeProvider";
import { loadMermaid } from "../mermaid";
import { fixSvgContrast, parseRgb } from "../mermaidSvg";
import { shareTokens, standaloneSvg } from "./capture";

let count = 0;

const PAINT = ["fill", "stroke", "color", "stop-color"];
const PLAIN = [...PAINT, "stroke-width", "font-family", "font-size", "font-weight"];

/** Mermaid leaves its colors to CSS variables, which only browsers know: writes down what they are. */
function resolveStyles(svg: SVGSVGElement) {
  for (const el of [svg, ...svg.querySelectorAll<SVGElement>("*")]) {
    const shown = getComputedStyle(el);
    for (const name of PLAIN) {
      const own = `${el.getAttribute(name) ?? ""}${el.style?.getPropertyValue(name) ?? ""}`;
      if (!/var\(|color/.test(own)) continue;
      let value = shown.getPropertyValue(name);
      const rgb = PAINT.includes(name) ? parseRgb(value) : null;
      if (rgb) {
        value = `rgb(${rgb.slice(0, 3).map(Math.round).join(",")})`;
        if (rgb[3] < 1 && (name === "fill" || name === "stroke")) el.setAttribute(`${name}-opacity`, String(rgb[3]));
      }
      el.style?.removeProperty(name);
      el.setAttribute(name, value);
    }
  }
  for (const name of Array.from(svg.style)) if (name.startsWith("--")) svg.style.removeProperty(name);
}

/**
 * Draws a Mermaid diagram as an SVG that stands on its own, in a font every computer has. `null` when the source has a mistake.
 */
export async function drawDiagram(source: string, mode: Mode): Promise<string | null> {
  const mermaid = await loadMermaid();
  const c = shareTokens(mode);
  const id = `share_mmd_${++count}`;
  mermaid.initialize({
    startOnLoad: false,
    securityLevel: "strict",
    suppressErrorRendering: true,
    theme: "base",
    fontFamily: "system-ui, sans-serif",
    themeVariables: {
      fontFamily: "system-ui, sans-serif",
      fontSize: "13px",
      background: c.bg,
      edgeLabelBackground: c.bg,
      darkMode: mode === "dark",
      primaryColor: c.surface,
      primaryTextColor: c.text,
      primaryBorderColor: c.textMuted,
      lineColor: c.textMuted,
      textColor: c.text,
      mainBkg: c.surface,
      nodeBorder: c.textMuted,
      activeTaskBkgColor: c.accent,
      activeTaskBorderColor: c.accent,
    },
  });
  const host = document.createElement("div");
  Object.assign(host.style, { position: "fixed", left: "-10000px", top: "0" });
  document.body.appendChild(host);
  try {
    await mermaid.parse(source);
    host.innerHTML = (await mermaid.render(id, source)).svg;
    fixSvgContrast(host);
    const svg = host.querySelector("svg");
    if (!svg) return null;
    resolveStyles(svg);
    svg.style.removeProperty("max-width");
    // As large as it was laid out; a chat would stretch it.
    svg.setAttribute("width", String(svg.viewBox.baseVal.width || 600));
    svg.removeAttribute("height");
    return standaloneSvg(svg.outerHTML);
  } catch {
    document.getElementById(`d${id}`)?.remove();
    return null;
  } finally {
    host.remove();
  }
}
