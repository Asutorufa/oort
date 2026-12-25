/** Pictures of pages, elements and diagrams (#305). Everything is drawn in this browser. */
import type { CanvasThemeTokens } from "../../components/canvas/srcdoc";
import { token, type Mode } from "../../theme/ThemeProvider";
import { CAPTURE_REQUEST, CAPTURE_RESULT, withCaptureScript } from "./captureScript";
import { fitScale, MAX_HEIGHT, PNG_SCALE } from "./scale";

export interface Picture {
  blob: Blob;
  width: number;
  height: number;
  /** Below [`PNG_SCALE`] when the page is too tall to be drawn at full size. */
  scale: number;
}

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
  const scale = fitScale(width, height);
  const canvas = document.createElement("canvas");
  canvas.width = Math.floor(width * scale);
  canvas.height = Math.floor(height * scale);
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("no canvas");
  if (background) {
    ctx.fillStyle = background;
    ctx.fillRect(0, 0, canvas.width, canvas.height);
  }
  // Pictures inside of an SVG picture may still be decoding when it says it has loaded.
  await img.decode().catch(() => undefined);
  if (url.startsWith("data:image/svg")) await wait(80);
  ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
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

/** An SVG on its own: with a namespace and a size, as programs outside of a browser need it. */
export function standaloneSvg(svg: string): string {
  const tpl = document.createElement("template");
  tpl.innerHTML = svg.trim();
  const el = tpl.content.querySelector("svg");
  if (!el) return svg;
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
    frame.contentWindow?.postMessage({ type: CAPTURE_REQUEST, maxHeight: MAX_HEIGHT }, "*");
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
  for (const el of doc.querySelectorAll("iframe[srcdoc]")) {
    const img = doc.createElement("img");
    const height = parseInt((el as HTMLElement).style.height, 10) || 520;
    try {
      const p = await capturePage(el.getAttribute("srcdoc") ?? "", { width: Math.min(width, 760) - 88, height, settle: SETTLE_MS });
      img.src = await blobToDataUrl(p.blob);
      img.style.width = "100%";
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

const skipHidden = (el: Node) => !(el instanceof Element && el.hasAttribute("data-share-skip"));

/** An element of the app as a PNG. */
export async function captureElement(el: HTMLElement, background?: string): Promise<Picture> {
  const { domToBlob } = await import("modern-screenshot");
  const { width, height } = el.getBoundingClientRect();
  const scale = fitScale(width, height);
  const blob = await domToBlob(el, { scale, type: "image/png", backgroundColor: background ?? null, filter: skipHidden });
  return { blob, width, height, scale };
}

/** An element of the app as one SVG that needs nothing else. */
export async function elementToSvg(el: HTMLElement): Promise<string> {
  const { domToForeignObjectSvg } = await import("modern-screenshot");
  const svg = await domToForeignObjectSvg(el, { filter: skipHidden });
  return new XMLSerializer().serializeToString(svg);
}

/** What canvases and shared pages are colored with. */
export function shareTokens(mode: Mode): CanvasThemeTokens {
  const v = (name: string) => token(name, mode);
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
