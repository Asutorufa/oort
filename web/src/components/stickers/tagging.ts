/**
 * Background auto-tagging (#45). The browser, not the server, extracts one frame per sticker
 * (WebM through a video and a canvas, TGS through lottie's SVG renderer), lays 16 of them out as
 * a numbered 4×4 contact sheet (1024×1024) and sends each sheet to the vision model. Jobs live
 * outside React, so they keep running while the settings page changes.
 */
import { useSyncExternalStore } from "react";
import { stickers as api, stickerUrl, type Sticker } from "../../api/stickers";
import { loadTgs } from "./Sticker";

export const SHEET = 1024;
const GRID = 4;
const CELL = SHEET / GRID;
export const PER_SHEET = GRID * GRID;

export interface TagJob {
  pack: string;
  done: number;
  total: number;
  batch: number;
  batches: number;
  running: boolean;
  error: string | null;
}

const jobs = new Map<string, TagJob>();
const cancels = new Map<string, AbortController>();
const listeners = new Set<() => void>();
let snapshot: Record<string, TagJob> = {};

function set(job: TagJob) {
  jobs.set(job.pack, job);
  snapshot = Object.fromEntries(jobs);
  for (const l of listeners) l();
}

export function useTagJobs(): Record<string, TagJob> {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => snapshot,
  );
}

const loadImage = (src: string) =>
  new Promise<HTMLImageElement>((resolve, reject) => {
    const img = new Image();
    img.decoding = "async";
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error(`could not load ${src}`));
    img.src = src;
  });

function once(el: EventTarget, ok: string, timeoutMs = 15000) {
  return new Promise<void>((resolve, reject) => {
    const timer = window.setTimeout(() => reject(new Error("timed out")), timeoutMs);
    el.addEventListener(ok, () => (window.clearTimeout(timer), resolve()), { once: true });
    el.addEventListener("error", () => (window.clearTimeout(timer), reject(new Error("media error"))), { once: true });
  });
}

async function videoFrame(url: string): Promise<HTMLCanvasElement> {
  const v = document.createElement("video");
  v.muted = true;
  v.playsInline = true;
  v.preload = "auto";
  v.src = url;
  await once(v, "loadeddata");
  const at = Number.isFinite(v.duration) && v.duration > 0 ? Math.min(v.duration / 2, 1) : 0;
  if (at > 0) {
    v.currentTime = at;
    await once(v, "seeked");
  }
  const c = document.createElement("canvas");
  c.width = v.videoWidth || 512;
  c.height = v.videoHeight || 512;
  c.getContext("2d")!.drawImage(v, 0, 0, c.width, c.height);
  v.removeAttribute("src");
  v.load();
  return c;
}

async function tgsFrame(url: string): Promise<HTMLImageElement> {
  const [{ default: lottie }, data] = await Promise.all([import("lottie-web/build/player/lottie_light"), loadTgs(url)]);
  const host = document.createElement("div");
  host.style.cssText = "position:fixed;left:-10000px;top:0;width:512px;height:512px;";
  document.body.appendChild(host);
  try {
    const anim = lottie.loadAnimation({ container: host, renderer: "svg", loop: false, autoplay: false, animationData: structuredClone(data) });
    await new Promise<void>((r) => (anim.isLoaded ? r() : anim.addEventListener("DOMLoaded", () => r())));
    // The middle frame shows the expression, not a wind-up.
    anim.goToAndStop(Math.floor(anim.totalFrames / 2), true);
    const svg = host.querySelector("svg")!;
    svg.setAttribute("xmlns", "http://www.w3.org/2000/svg");
    svg.setAttribute("width", "512");
    svg.setAttribute("height", "512");
    const blob = new Blob([new XMLSerializer().serializeToString(svg)], { type: "image/svg+xml" });
    const src = URL.createObjectURL(blob);
    try {
      return await loadImage(src);
    } finally {
      URL.revokeObjectURL(src);
      anim.destroy();
    }
  } finally {
    host.remove();
  }
}

/** One representative frame of a sticker. */
export function frameOf(s: Sticker): Promise<CanvasImageSource & { width: number; height: number }> {
  const url = stickerUrl(s);
  if (s.format === "webm") return videoFrame(url);
  if (s.format === "tgs") return tgsFrame(url);
  return loadImage(url);
}

/** A numbered 4×4 sheet of up to 16 stickers, as a JPEG data URL. */
export async function contactSheet(cells: Sticker[]): Promise<string> {
  const c = document.createElement("canvas");
  c.width = c.height = SHEET;
  const g = c.getContext("2d")!;
  g.fillStyle = "#ffffff";
  g.fillRect(0, 0, SHEET, SHEET);
  g.strokeStyle = "#d0d0d0";
  g.lineWidth = 2;
  for (let i = 1; i < GRID; i++) {
    g.beginPath();
    g.moveTo(i * CELL, 0);
    g.lineTo(i * CELL, SHEET);
    g.moveTo(0, i * CELL);
    g.lineTo(SHEET, i * CELL);
    g.stroke();
  }
  for (let i = 0; i < cells.length; i++) {
    const x = (i % GRID) * CELL;
    const y = Math.floor(i / GRID) * CELL;
    try {
      const f = await frameOf(cells[i]);
      const pad = 30;
      const box = CELL - pad * 2;
      const scale = Math.min(box / (f.width || box), box / (f.height || box));
      const w = (f.width || box) * scale;
      const h = (f.height || box) * scale;
      g.drawImage(f, x + (CELL - w) / 2, y + pad + (box - h) / 2 + 6, w, h);
    } catch {
      // An unreadable frame leaves its cell blank; the model skips it.
    }
    const label = `#${String(i + 1).padStart(2, "0")}`;
    g.font = "bold 26px system-ui, sans-serif";
    g.fillStyle = "#111";
    g.fillRect(x + 6, y + 6, 62, 32);
    g.fillStyle = "#fff";
    g.fillText(label, x + 12, y + 31);
  }
  return c.toDataURL("image/jpeg", 0.85);
}

export interface TagOptions {
  provider_id?: string;
  model?: string;
  lang?: string;
  /** Tag every sticker, not just the untagged ones. */
  all?: boolean;
}

/** Starts (or restarts) tagging a pack in the background. */
export function startTagging(pack: string, stickers: Sticker[], opts: TagOptions) {
  cancels.get(pack)?.abort();
  const ctrl = new AbortController();
  cancels.set(pack, ctrl);
  const todo = stickers.filter((s) => s.pack_id === pack && (opts.all || !s.tagged));
  const batches = Math.ceil(todo.length / PER_SHEET);
  let job: TagJob = { pack, done: 0, total: todo.length, batch: 0, batches, running: todo.length > 0, error: null };
  set(job);
  void (async () => {
    for (let b = 0; b < batches; b++) {
      if (ctrl.signal.aborted) break;
      const cells = todo.slice(b * PER_SHEET, (b + 1) * PER_SHEET);
      job = { ...job, batch: b + 1 };
      set(job);
      try {
        const image = await contactSheet(cells);
        if (ctrl.signal.aborted) break;
        await api.tag(pack, { image, stickers: cells.map((s) => s.id), provider_id: opts.provider_id, model: opts.model, lang: opts.lang });
        job = { ...job, done: job.done + cells.length };
        set(job);
      } catch (e) {
        job = { ...job, running: false, error: e instanceof Error ? e.message : String(e) };
        set(job);
        return;
      }
    }
    set({ ...job, running: false });
    cancels.delete(pack);
  })();
}

export function stopTagging(pack: string) {
  cancels.get(pack)?.abort();
  cancels.delete(pack);
  const job = jobs.get(pack);
  if (job) set({ ...job, running: false });
}
