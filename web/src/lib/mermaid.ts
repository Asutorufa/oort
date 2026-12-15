/**
 * The bundled Mermaid, loaded once on first use, shared by chat blocks and the Canvas.
 */

export type MermaidApi = typeof import("mermaid").default;

let mermaidPromise: Promise<MermaidApi> | null = null;

export function loadMermaid(): Promise<MermaidApi> {
  if (!mermaidPromise) {
    mermaidPromise = import("mermaid").then((m) => m.default);
  }
  return mermaidPromise;
}

const SVG_NS = "http://www.w3.org/2000/svg";
let staleForeignObject: boolean | null = null;

/**
 * Whether this browser keeps a `<foreignObject>`'s old size after its `width`/`height` change.
 *
 * Mermaid's HTML labels create each label's foreignObject at 10× the wrapping width (1200px),
 * measure the text, then shrink it to fit. Some Chromium builds (seen in Helium on Windows) keep
 * the computed 1200px after the attributes change, so every node measures ~1200px square and the
 * layout grows to thousands of units: tiny nodes lost in a huge, mostly empty diagram. The probe
 * repeats those steps on a throwaway element once and remembers the answer.
 */
export function hasStaleForeignObjectResize(doc: Document = document): boolean {
  if (staleForeignObject !== null) return staleForeignObject;
  staleForeignObject = false;
  if (!doc.body) return false;
  const host = doc.createElement("div");
  host.style.cssText = "position:fixed;left:0;top:0;opacity:0;pointer-events:none;";
  const svg = doc.createElementNS(SVG_NS, "svg");
  const fo = doc.createElementNS(SVG_NS, "foreignObject");
  fo.setAttribute("width", "1200px");
  fo.setAttribute("height", "1200px");
  const div = doc.createElement("div");
  div.style.cssText = "display:table-cell;white-space:nowrap;line-height:1.5;";
  div.textContent = "probe";
  fo.append(div);
  svg.append(fo);
  host.append(svg);
  doc.body.append(host);
  try {
    div.getBoundingClientRect();
    fo.setAttribute("width", "40");
    fo.setAttribute("height", "20");
    const box = fo.getBBox();
    staleForeignObject = box.width > 100 || box.height > 100;
  } catch {
    staleForeignObject = false;
  } finally {
    host.remove();
  }
  return staleForeignObject;
}

/**
 * Label options for `mermaid.initialize`: SVG text labels where foreignObject resizing is
 * broken, Mermaid's default HTML labels everywhere else.
 */
export function mermaidLabelConfig(): { htmlLabels?: false } {
  return hasStaleForeignObjectResize() ? { htmlLabels: false } : {};
}
