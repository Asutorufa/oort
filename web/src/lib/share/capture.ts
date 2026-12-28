/** Pictures of pages, elements and diagrams (#305). Everything is drawn in this browser. */
import type { ShareTable } from "../../api/share";
import type { CanvasThemeTokens } from "../../components/canvas/srcdoc";
import { token, type Mode, type ThemeName } from "../../theme/ThemeProvider";
import { CAPTURE_REQUEST, CAPTURE_RESULT, withCaptureScript } from "./captureScript";
import { portablePicture } from "./pictures";
import { encodePng } from "./png";
import { fitScale, maxHeight, PNG_SCALE, stripScale } from "./scale";

export interface Picture {
  blob: Blob;
  width: number;
  height: number;
  /** Below [`PNG_SCALE`] when the page is too large to be drawn at full size. */
  scale: number;
}

/** Rows drawn at a time when a picture is too tall for one canvas. */
const STRIP_ROWS = 2048;
/** Browsers before 2023 lack this, and get one canvas at a lower scale. */
const canStrip = () => typeof CompressionStream !== "undefined";

const wait = (ms: number) => new Promise<void>((r) => window.setTimeout(r, ms));

export function svgDataUrl(svg: string): string {
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

/** The same in base64, the only form the server takes pictures in. */
export function svgBase64Url(svg: string): string {
  const bytes = new TextEncoder().encode(svg);
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return `data:image/svg+xml;base64,${btoa(binary)}`;
}

export function blobToDataUrl(blob: Blob): Promise<string> {
  return new Promise((ok, fail) => {
    const r = new FileReader();
    r.onload = () => ok(String(r.result));
    r.onerror = () => fail(r.error ?? new Error("unreadable"));
    r.readAsDataURL(blob);
  });
}

/** Draws a picture (data URL) at `scale`, on `background` when it is see-through. */
export async function rasterize(url: string, size: { width: number; height: number } | null, background?: string): Promise<Picture> {
  const img = new Image();
  img.decoding = "sync";
  await new Promise<void>((ok, fail) => {
    img.onload = () => ok();
    img.onerror = () => fail(new Error("the picture cannot be drawn"));
    img.src = url;
  });
  const width = Math.ceil(size?.width || img.naturalWidth || 800);
  const height = Math.ceil(size?.height || img.naturalHeight || 600);
  const whole = fitScale(width, height);
  const scale = canStrip() ? Math.max(whole, stripScale(width, height)) : whole;
  const [w, h] = [Math.floor(width * scale), Math.floor(height * scale)];
  const inStrips = scale > whole;
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = inStrips ? Math.min(STRIP_ROWS, h) : h;
  const ctx = canvas.getContext("2d", { willReadFrequently: inStrips });
  if (!ctx) throw new Error("no canvas");
  // Always the whole picture, moved up by `y`: strips cut out of it would show their seams.
  const paint = (y: number) => {
    ctx.clearRect(0, 0, w, canvas.height);
    if (background) {
      ctx.fillStyle = background;
      ctx.fillRect(0, 0, w, canvas.height);
    }
    ctx.drawImage(img, 0, -y, w, h);
  };
  // Pictures inside of an SVG picture may still be decoding when it says it has loaded.
  await img.decode().catch(() => undefined);
  if (url.startsWith("data:image/svg")) await wait(80);
  if (inStrips) {
    const blob = await encodePng(w, h, STRIP_ROWS, (y, rows) => {
      paint(y);
      return ctx.getImageData(0, 0, w, rows).data;
    });
    return { blob, width, height, scale };
  }
  paint(0);
  const blob = await new Promise<Blob | null>((ok) => canvas.toBlob(ok, "image/png"));
  if (!blob) throw new Error("the picture is too large");
  return { blob, width, height, scale };
}

/** The size an SVG says it has: its `viewBox`, else its `width` and `height`. */
export function svgSize(svg: string): { width: number; height: number } | null {
  const tpl = document.createElement("template");
  tpl.innerHTML = svg;
  const el = tpl.content.querySelector("svg");
  if (!el) return null;
  const px = (name: string) => {
    const v = el.getAttribute(name)?.trim() ?? "";
    return /^[\d.]+(px)?$/.test(v) ? parseFloat(v) : 0;
  };
  const box = (el.getAttribute("viewBox") ?? "").trim().split(/[\s,]+/).map(Number);
  const [w, h] = [px("width"), px("height")];
  if (w > 0 && h > 0) return { width: w, height: h };
  if (box.length === 4 && box[2] > 0 && box[3] > 0) {
    const width = w || Math.max(box[2], 480);
    return { width, height: (width * box[3]) / box[2] };
  }
  return null;
}

/**
 * An SVG on its own: with a namespace and a size, as programs outside of a browser need it. With
 * `theme` it also gets what the page of a canvas gives it: its variables, text color and font.
 */
export function standaloneSvg(svg: string, theme?: CanvasThemeTokens): string {
  const tpl = document.createElement("template");
  tpl.innerHTML = svg.trim();
  const el = tpl.content.querySelector("svg");
  if (!el) return svg;
  if (theme) {
    const { bg, surface, text, textSecondary, textMuted, border, accent, ok, warn, danger } = theme;
    const vars = { bg, surface, text, "text-secondary": textSecondary, "text-muted": textMuted, border, accent, ok, warn, danger };
    const given = Object.entries(vars).map(([name, value]) => `--${name}:${value}`);
    el.setAttribute("style", `${given.join(";")};color:${text};font-family:system-ui,sans-serif;${el.getAttribute("style") ?? ""}`);
  }
  const size = svgSize(svg);
  if (size) {
    if (!el.getAttribute("viewBox")) el.setAttribute("viewBox", `0 0 ${size.width} ${size.height}`);
    el.setAttribute("width", String(Math.ceil(size.width)));
    el.setAttribute("height", String(Math.ceil(size.height)));
  }
  return new XMLSerializer().serializeToString(el);
}

/**
 * Draws an HTML page. It runs in a sandboxed frame without access to the app, gets `settle`
 * milliseconds to set itself up, and hands back a picture of itself.
 */
export async function capturePage(html: string, opts: { width: number; height: number; settle?: number; background?: string }): Promise<Picture> {
  const frame = document.createElement("iframe");
  frame.setAttribute("sandbox", "allow-scripts");
  frame.setAttribute("aria-hidden", "true");
  frame.tabIndex = -1;
  // On screen but invisible: browsers stop the clocks of frames nobody could see.
  Object.assign(frame.style, { position: "fixed", left: "0", top: "0", width: `${opts.width}px`, height: `${opts.height}px`, border: "0", opacity: "0", pointerEvents: "none", zIndex: "-1" });
  let onMessage: ((e: MessageEvent) => void) | undefined;
  try {
    const loaded = new Promise<void>((ok) => (frame.onload = () => ok()));
    frame.srcdoc = withCaptureScript(html);
    document.body.appendChild(frame);
    await Promise.race([loaded, wait(10_000)]);
    await wait(opts.settle ?? 60);
    const result = new Promise<{ svg: string; width: number; height: number }>((ok, fail) => {
      onMessage = (e) => {
        if (e.source !== frame.contentWindow || e.data?.type !== CAPTURE_RESULT) return;
        const { svg, width, height, error } = e.data as Record<string, unknown>;
        if (typeof svg === "string" && typeof width === "number" && typeof height === "number") ok({ svg, width, height });
        else fail(new Error(typeof error === "string" ? error : "the page cannot be drawn"));
      };
      window.addEventListener("message", onMessage);
      window.setTimeout(() => fail(new Error("the page did not answer")), 15_000);
    });
    frame.contentWindow?.postMessage({ type: CAPTURE_REQUEST, maxHeight: maxHeight(canStrip()) }, "*");
    const { svg, width, height } = await result;
    return await rasterize(svgDataUrl(svg), { width, height }, opts.background);
  } finally {
    if (onMessage) window.removeEventListener("message", onMessage);
    frame.remove();
  }
}

/** Time an interactive page gets to load and draw before its picture is taken. */
export const SETTLE_MS = 900;

/** A shared page as one picture. The canvases in it are drawn one by one first. */
export async function captureSharedPage(html: string, width: number): Promise<Picture> {
  const doc = new DOMParser().parseFromString(html, "text/html");
  // Wide cards scroll in the page; here they are made to fit.
  for (const el of doc.querySelectorAll(".widget-picture")) el.removeAttribute("style");
  for (const el of doc.querySelectorAll("iframe[srcdoc]")) {
    const img = doc.createElement("img");
    // One that fits its content is as tall as that, however little it is.
    const height = el.hasAttribute("data-fit") ? 40 : parseInt((el as HTMLElement).style.height, 10) || 520;
    try {
      const p = await capturePage(el.getAttribute("srcdoc") ?? "", { width: Math.min(width, 760) - 88, height, settle: SETTLE_MS });
      img.src = await blobToDataUrl(p.blob);
      img.style.width = "100%";
      img.style.maxHeight = "none";
    } catch {
      img.alt = el.getAttribute("title") ?? "";
    }
    el.replaceWith(img);
  }
  // A picture cannot be unfolded: what was chosen to be in it is shown.
  for (const d of doc.querySelectorAll("details")) d.setAttribute("open", "");
  // Nor can it be scrolled.
  const style = doc.createElement("style");
  style.textContent = ".code-block pre{white-space:pre-wrap;overflow-wrap:anywhere}";
  doc.head.appendChild(style);
  return capturePage(`<!doctype html>${doc.documentElement.outerHTML}`, { width, height: 200 });
}

/** The track and thumb of a slider are parts no copy of `el` has: they are painted on the copy. */
function paintSliders(el: HTMLElement) {
  const style = getComputedStyle(el.querySelector("input[type=range]") ?? el);
  const color = (name: string) => style.getPropertyValue(name);
  return (copy: Node) => {
    if (!(copy instanceof HTMLInputElement) || copy.type !== "range") return;
    const [min, max] = [Number(copy.min || 0), Number(copy.max || 100)];
    const at = Math.min(1, Math.max(0, (Number(copy.value) - min) / (max - min || 1)));
    const x = `calc(8px + (100% - 16px) * ${at})`;
    copy.type = "text";
    copy.value = "";
    copy.setAttribute("value", "");
    copy.style.background = [
      `radial-gradient(circle at ${x} 50%, ${color("--bg-elevated")} 6.5px, ${color("--border-strong")} 7px 8px, transparent 8.5px)`,
      `linear-gradient(to right, ${color("--primary")} ${x}, ${color("--bg-selected")} ${x}) center / 100% 4px no-repeat`,
    ].join(", ");
  };
}

/** How long a card waits for a picture in it. */
const LOAD_MS = 15_000;
/** What only another site has. `false`: read it as usual. */
const fetchFn = async (url: string) => (/^https?:/i.test(url) && !url.startsWith(window.location.origin) && (await portablePicture(url))) || false;
const skipHidden = (el: Node) => !(el instanceof Element && el.hasAttribute("data-share-skip"));

/** Widest a card gets to show what scrolls sideways in it. */
const MAX_UNROLLED = 3000;

/** What scrolls in `el` and is not all in sight. */
function scrollers(el: HTMLElement): { box: HTMLElement; more: number }[] {
  const out = [];
  for (const box of el.querySelectorAll<HTMLElement>("*")) {
    const more = box.scrollWidth - box.clientWidth;
    if (more <= 1 && box.scrollHeight - box.clientHeight <= 1) continue;
    const { overflowX, overflowY } = getComputedStyle(box);
    if (/auto|scroll/.test(`${overflowX} ${overflowY}`)) out.push({ box, more });
  }
  return out;
}

/**
 * Hands `make` an element without anything out of sight: a picture cannot be scrolled. If something
 * scrolls in `el`, that is a copy next to it, as wide and tall as its content.
 */
async function unrolled<T>(el: HTMLElement, make: (el: HTMLElement) => Promise<T>): Promise<T> {
  if (!scrollers(el).length || !el.parentElement) return make(el);
  const copy = el.cloneNode(true) as HTMLElement;
  copy.inert = true;
  let width = el.getBoundingClientRect().width;
  Object.assign(copy.style, { position: "fixed", left: "-10000px", top: "0", margin: "0", maxWidth: "none", width: `${width}px` });
  el.parentElement.append(copy);
  try {
    // What is inside of something wide may need more room again.
    for (let i = 0; i < 3; i++) {
      const found = scrollers(copy);
      if (!found.length) break;
      width = Math.min(MAX_UNROLLED, width + Math.max(0, ...found.map((f) => f.more)));
      copy.style.width = `${width}px`;
      for (const { box } of found) Object.assign(box.style, { maxHeight: "none", overflow: "hidden" });
    }
    return await make(copy);
  } finally {
    copy.remove();
  }
}

/** An element of the app as a PNG. */
export const captureElement = (el: HTMLElement, background?: string): Promise<Picture> =>
  unrolled(el, async (el) => {
    const { domToBlob } = await import("modern-screenshot");
    const { width, height } = el.getBoundingClientRect();
    const scale = fitScale(width, height);
    const blob = await domToBlob(el, { scale, type: "image/png", backgroundColor: background ?? null, filter: skipHidden, onCloneEachNode: paintSliders(el), timeout: LOAD_MS, fetchFn });
    return { blob, width, height, scale };
  });

/** An element of the app as one SVG that needs nothing else, and how wide it is. */
export const elementToSvg = (el: HTMLElement): Promise<{ svg: string; width: number }> =>
  unrolled(el, async (el) => {
    const { domToForeignObjectSvg } = await import("modern-screenshot");
    const svg = await domToForeignObjectSvg(el, { filter: skipHidden, onCloneEachNode: paintSliders(el), timeout: LOAD_MS, fetchFn });
    return { svg: new XMLSerializer().serializeToString(svg), width: el.getBoundingClientRect().width };
  });

/** What a table widget in `el` shows; `null` for other widgets and tables with controls of their own. */
export function shownTable(el: HTMLElement): ShareTable | null {
  const card = el.querySelector(".widget-card.widget-table");
  const table = card?.querySelector("table");
  if (!table || card?.querySelector(".wcontrols")) return null;
  const cells = (row: Element, tag: string) => [...row.querySelectorAll(`:scope > ${tag}:not(.col-check, .col-expand, .col-actions, .row-actions)`)].map((c) => c.textContent ?? "");
  const rows: ShareTable["rows"] = [];
  for (const tr of table.querySelectorAll("tbody > tr")) {
    const last = rows.at(-1);
    if (!tr.classList.contains("table-detail-row")) rows.push({ cells: cells(tr, "td") });
    else if (last) last.detail = tr.textContent ?? "";
  }
  return { columns: cells(table.tHead?.rows[0] ?? table, "th"), rows };
}

/** What canvases and shared pages are colored with. */
export function shareTokens(mode: Mode, theme?: ThemeName): CanvasThemeTokens {
  const v = (name: string) => token(name, mode, theme);
  return {
    bg: v("--bg-canvas"),
    surface: v("--bg-surface"),
    text: v("--text-primary"),
    textSecondary: v("--text-secondary"),
    textMuted: v("--text-muted"),
    border: v("--border-default"),
    accent: v("--accent"),
    ok: v("--ok"),
    warn: v("--warn"),
    danger: v("--danger"),
  };
}

export { PNG_SCALE };
