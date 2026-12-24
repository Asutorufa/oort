/** What Mermaid draws, made fit for display: a size of its own and readable labels. */

export interface RenderedSvg {
  html: string;
  width: number;
  height: number;
}

export function normalizeMermaidSvg(raw: string): RenderedSvg {
  // Use the HTML5 parser (<template>) rather than strict `image/svg+xml` DOMParser,
  // because Mermaid's <foreignObject> labels contain HTML5 tags like `<br>` that
  // would cause strict XML parsing to truncate the rest of the diagram.
  const tpl = document.createElement("template");
  tpl.innerHTML = raw.trim();
  const svg = tpl.content.querySelector("svg");
  if (!svg) return { html: raw, width: 600, height: 400 };

  let width = 0;
  let height = 0;
  const vb = svg.getAttribute("viewBox");
  if (vb) {
    const parts = vb
      .trim()
      .split(/[\s,]+/)
      .map(Number);
    if (parts.length === 4 && parts[2] > 0 && parts[3] > 0) {
      width = parts[2];
      height = parts[3];
    }
  }
  if (!width || !height) {
    const wAttr = parseFloat(svg.getAttribute("width") || "");
    const hAttr = parseFloat(svg.getAttribute("height") || "");
    width = Number.isFinite(wAttr) && wAttr > 0 ? wAttr : 600;
    height = Number.isFinite(hAttr) && hAttr > 0 ? hAttr : 400;
    if (!vb) svg.setAttribute("viewBox", `0 0 ${width} ${height}`);
  }

  // Strip Mermaid's `width="100%"` + `style="max-width: ..."` quirk so the SVG fills its
  // explicitly sized wrapper instead of collapsing to ~300px inside flex containers.
  svg.setAttribute("width", "100%");
  svg.setAttribute("height", "100%");
  svg.style.removeProperty("max-width");
  svg.setAttribute("preserveAspectRatio", "xMidYMid meet");

  return {
    html: svg.outerHTML,
    width: Math.ceil(width),
    height: Math.ceil(height),
  };
}

export function parseRgb(color: string): [number, number, number, number] | null {
  const m = color.match(
    /rgba?\(\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)(?:\s*,\s*([\d.]+))?\s*\)/i,
  );
  if (m) return [Number(m[1]), Number(m[2]), Number(m[3]), m[4] === undefined ? 1 : Number(m[4])];
  // Colors Mermaid derives in CSS (`color-mix()`, relative colors) compute to `color(srgb r g b / a)`.
  const c = color.match(/^color\(srgb\s+([^\s/]+)\s+([^\s/]+)\s+([^\s/)]+)(?:\s*\/\s*([^\s)]+))?\s*\)$/i);
  if (!c) return null;
  const channel = (v: string) => Math.max(0, Math.min(1, Number(v) || 0)) * 255;
  return [channel(c[1]), channel(c[2]), channel(c[3]), c[4] === undefined ? 1 : Number(c[4]) || 0];
}

function relativeLuminance(r: number, g: number, b: number): number {
  const toLinear = (v: number) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  };
  return 0.2126 * toLinear(r) + 0.7152 * toLinear(g) + 0.0722 * toLinear(b);
}

function contrastRatio(l1: number, l2: number): number {
  const hi = Math.max(l1, l2);
  const lo = Math.min(l1, l2);
  return (hi + 0.05) / (lo + 0.05);
}

/**
 * Ensures text inside custom-styled Mermaid nodes (e.g. `style A fill:#e8f4fd` generated
 * by LLMs assuming a light canvas) always maintains readable WCAG AA contrast in both
 * light and dark themes.
 */
export function fixSvgContrast(container: HTMLElement | null) {
  if (!container) return;
  const groups = container.querySelectorAll<SVGGElement>(
    "g.node, g.cluster, g.stateGroup, g.statediagram-state",
  );
  for (const g of groups) {
    // Pick the primary background shape of this node (skip shapes nested inside labels/clusters).
    let bgLum: number | null = null;
    const shapes = g.querySelectorAll<SVGElement>("rect, polygon, circle, ellipse, path");
    for (const shape of shapes) {
      if (shape.closest("g.label, g.cluster-label")) continue;
      if (g.classList.contains("cluster") && shape.closest("g.node")) continue;
      const rgb = parseRgb(getComputedStyle(shape).fill);
      if (rgb && rgb[3] > 0.35) {
        bgLum = relativeLuminance(rgb[0], rgb[1], rgb[2]);
        break;
      }
    }
    if (bgLum === null) continue;

    const readable = bgLum > 0.42 ? "#18181b" : "#f4f4f5";
    const labelRoot = g.classList.contains("cluster")
      ? g.querySelector<Element>(":scope > g.cluster-label")
      : g;
    if (!labelRoot) continue;

    const htmlLabels = labelRoot.querySelectorAll<HTMLElement>(
      "foreignObject span, foreignObject p, foreignObject div",
    );
    for (const el of htmlLabels) {
      const rgb = parseRgb(getComputedStyle(el).color);
      if (!rgb) continue;
      const textLum = relativeLuminance(rgb[0], rgb[1], rgb[2]);
      if (contrastRatio(bgLum, textLum) < 4.5) {
        el.style.setProperty("color", readable, "important");
      }
    }

    const svgTexts = labelRoot.querySelectorAll<SVGElement>("text, tspan");
    for (const el of svgTexts) {
      const rgb = parseRgb(getComputedStyle(el).fill);
      if (!rgb) continue;
      const textLum = relativeLuminance(rgb[0], rgb[1], rgb[2]);
      if (contrastRatio(bgLum, textLum) < 4.5) {
        el.style.setProperty("fill", readable, "important");
      }
    }
  }
}
