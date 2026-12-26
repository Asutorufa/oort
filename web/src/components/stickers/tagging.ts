/**
 * Background auto-tagging (#45). The browser, not the server, extracts frames per sticker
 * (no ffmpeg on the server): a single clean frame for static stickers, or a 4-frame chronological
 * filmstrip for animated stickers (WebM via video seeking, TGS via lottie SVG, animated GIF/WebP
 * via ImageDecoder when available). Stickers are sent in small multi-image batches so the vision
 * model sees each sticker at high resolution without 4×4 grid misalignment. Jobs live outside
 * React, so they keep running while the settings page changes.
 */
import { useSyncExternalStore } from "react";
import { stickers as api, stickerUrl, type Sticker, type StickerTagItem } from "../../api/stickers";
import { loadTgs } from "./Sticker";

/** Stickers per multi-image API batch. */
export const PER_BATCH = 5;
const CONCURRENCY = 2;
const STATIC_SIZE = 384;
const FILMSTRIP_CELL = 256;
const SAMPLE_RATIOS = [0.12, 0.38, 0.64, 0.88] as const;
const BG_NEUTRAL = "#e6e6e6";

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

type FrameSource = CanvasImageSource & { width: number; height: number };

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

function nextPaintedFrame(v: HTMLVideoElement): Promise<void> {
  const rvfc = (v as HTMLVideoElement & { requestVideoFrameCallback?: (cb: () => void) => number }).requestVideoFrameCallback;
  if (typeof rvfc === "function") {
    return new Promise((resolve) => {
      let done = false;
      const finish = () => {
        if (done) return;
        done = true;
        resolve();
      };
      const timer = window.setTimeout(finish, 120);
      rvfc.call(v, () => {
        window.clearTimeout(timer);
        finish();
      });
    });
  }
  return new Promise((resolve) => window.requestAnimationFrame(() => resolve()));
}

function snapVideo(v: HTMLVideoElement): HTMLCanvasElement {
  const c = document.createElement("canvas");
  c.width = v.videoWidth || 512;
  c.height = v.videoHeight || 512;
  c.getContext("2d")!.drawImage(v, 0, 0, c.width, c.height);
  return c;
}

async function videoFrames(url: string): Promise<HTMLCanvasElement[]> {
  const v = document.createElement("video");
  v.muted = true;
  v.playsInline = true;
  v.preload = "auto";
  v.src = url;
  try {
    await once(v, "loadeddata");
    const dur = Number.isFinite(v.duration) && v.duration > 0 ? v.duration : 0;
    if (dur < 0.15) {
      return [snapVideo(v)];
    }
    const times = SAMPLE_RATIOS.map((r) => Math.max(0, Math.min(dur - 0.02, dur * r)));
    const out: HTMLCanvasElement[] = [];
    for (const at of times) {
      if (Math.abs(v.currentTime - at) > 0.01) {
        v.currentTime = at;
        await once(v, "seeked");
        await nextPaintedFrame(v);
      }
      out.push(snapVideo(v));
    }
    return out;
  } finally {
    v.removeAttribute("src");
    v.load();
  }
}

async function tgsFrames(url: string): Promise<HTMLImageElement[]> {
  const [{ default: lottie }, data] = await Promise.all([import("lottie-web/build/player/lottie_light"), loadTgs(url)]);
  const host = document.createElement("div");
  host.style.cssText = "position:fixed;left:-10000px;top:0;width:512px;height:512px;";
  document.body.appendChild(host);
  try {
    const anim = lottie.loadAnimation({
      container: host,
      renderer: "svg",
      loop: false,
      autoplay: false,
      animationData: structuredClone(data),
    });
    await new Promise<void>((r) => (anim.isLoaded ? r() : anim.addEventListener("DOMLoaded", () => r())));
    const total = Math.max(1, Math.floor(anim.totalFrames));
    const indices = total <= 1 ? [0] : [...new Set(SAMPLE_RATIOS.map((r) => Math.min(total - 1, Math.floor(total * r))))];
    const out: HTMLImageElement[] = [];
    try {
      for (const idx of indices) {
        anim.goToAndStop(idx, true);
        const svg = host.querySelector("svg")!;
        svg.setAttribute("xmlns", "http://www.w3.org/2000/svg");
        svg.setAttribute("width", "512");
        svg.setAttribute("height", "512");
        const blob = new Blob([new XMLSerializer().serializeToString(svg)], { type: "image/svg+xml" });
        const src = URL.createObjectURL(blob);
        try {
          out.push(await loadImage(src));
        } finally {
          URL.revokeObjectURL(src);
        }
      }
      return out;
    } finally {
      anim.destroy();
    }
  } finally {
    host.remove();
  }
}

interface ImageDecoderLike {
  tracks: { ready: Promise<void>; selectedTrack: { frameCount: number } | null };
  decode(opts: { frameIndex: number }): Promise<{ image: VideoFrame }>;
  close(): void;
}
type ImageDecoderCtor = new (init: { data: ArrayBuffer; type: string }) => ImageDecoderLike;

/** Decodes multi-frame GIF/WebP stickers using the browser's native ImageDecoder when supported. */
async function animatedImageFrames(url: string, format: "gif" | "webp"): Promise<FrameSource[] | null> {
  const Ctor = (globalThis as unknown as { ImageDecoder?: ImageDecoderCtor }).ImageDecoder;
  if (typeof Ctor !== "function") return null;
  const mime = format === "gif" ? "image/gif" : "image/webp";
  try {
    const res = await fetch(url);
    if (!res.ok) return null;
    const buf = await res.arrayBuffer();
    const decoder = new Ctor({ data: buf, type: mime });
    try {
      await decoder.tracks.ready;
      const count = decoder.tracks.selectedTrack?.frameCount ?? 1;
      if (count <= 1) return null;
      const indices = [...new Set(SAMPLE_RATIOS.map((r) => Math.min(count - 1, Math.floor(count * r))))];
      const out: HTMLCanvasElement[] = [];
      for (const frameIndex of indices) {
        const { image } = await decoder.decode({ frameIndex });
        try {
          const c = document.createElement("canvas");
          c.width = image.displayWidth || 512;
          c.height = image.displayHeight || 512;
          c.getContext("2d")!.drawImage(image, 0, 0, c.width, c.height);
          out.push(c);
        } finally {
          image.close();
        }
      }
      return out.length > 1 ? out : null;
    } finally {
      decoder.close();
    }
  } catch {
    return null;
  }
}

/** Extracts 1 frame for static stickers or up to 4 key frames for animated stickers. */
export async function framesOf(s: Sticker): Promise<{ frames: FrameSource[]; animated: boolean }> {
  const url = stickerUrl(s);
  if (s.format === "webm") {
    const frames = await videoFrames(url);
    return { frames, animated: frames.length > 1 };
  }
  if (s.format === "tgs") {
    const frames = await tgsFrames(url);
    return { frames, animated: frames.length > 1 };
  }
  if (s.format === "gif" || s.format === "webp") {
    const animated = await animatedImageFrames(url, s.format);
    if (animated) return { frames: animated, animated: true };
  }
  return { frames: [await loadImage(url)], animated: false };
}

function drawFitted(g: CanvasRenderingContext2D, f: FrameSource, x: number, y: number, w: number, h: number, pad: number) {
  const boxW = w - pad * 2;
  const boxH = h - pad * 2;
  const sw = f.width || boxW;
  const sh = f.height || boxH;
  const scale = Math.min(boxW / sw, boxH / sh);
  const dw = sw * scale;
  const dh = sh * scale;
  g.drawImage(f, x + (w - dw) / 2, y + (h - dh) / 2, dw, dh);
}

/** Renders one sticker into a clean static JPEG or a left-to-right chronological filmstrip. */
export async function renderTagItem(s: Sticker): Promise<StickerTagItem> {
  const { frames, animated } = await framesOf(s);
  const c = document.createElement("canvas");
  if (animated && frames.length > 1) {
    c.width = FILMSTRIP_CELL * frames.length;
    c.height = FILMSTRIP_CELL;
    const g = c.getContext("2d")!;
    g.fillStyle = BG_NEUTRAL;
    g.fillRect(0, 0, c.width, c.height);
    g.strokeStyle = "#c4c4c4";
    g.lineWidth = 2;
    for (let i = 1; i < frames.length; i++) {
      g.beginPath();
      g.moveTo(i * FILMSTRIP_CELL, 0);
      g.lineTo(i * FILMSTRIP_CELL, c.height);
      g.stroke();
    }
    for (let i = 0; i < frames.length; i++) {
      const x = i * FILMSTRIP_CELL;
      drawFitted(g, frames[i], x, 0, FILMSTRIP_CELL, FILMSTRIP_CELL, 10);
      g.fillStyle = "rgba(17, 17, 17, 0.78)";
      g.fillRect(x + 6, 6, 26, 24);
      g.font = "bold 16px system-ui, sans-serif";
      g.fillStyle = "#ffffff";
      g.fillText(String(i + 1), x + 14, 24);
    }
    return { id: s.id, image: c.toDataURL("image/jpeg", 0.88), animated: true, frames: frames.length };
  }
  c.width = STATIC_SIZE;
  c.height = STATIC_SIZE;
  const g = c.getContext("2d")!;
  g.fillStyle = BG_NEUTRAL;
  g.fillRect(0, 0, c.width, c.height);
  if (frames[0]) drawFitted(g, frames[0], 0, 0, STATIC_SIZE, STATIC_SIZE, 12);
  return { id: s.id, image: c.toDataURL("image/jpeg", 0.88), animated: false };
}

export interface TagOptions {
  provider_id?: string;
  model?: string;
  lang?: string;
  /** Tag every sticker, not just the untagged ones. */
  all?: boolean;
  /** Allow the model's emoji to replace an existing emoji. */
  overwrite_emoji?: boolean;
}

/** Re-tags a single sticker on demand (used from the editor and lightbox). */
export async function tagSingle(sticker: Sticker, opts: TagOptions): Promise<Sticker> {
  const item = await renderTagItem(sticker);
  const updated = await api.tag(sticker.pack_id, {
    items: [item],
    provider_id: opts.provider_id,
    model: opts.model,
    lang: opts.lang,
    overwrite_emoji: opts.overwrite_emoji ?? true,
  });
  return updated[0] ?? sticker;
}

/** Starts (or restarts) tagging a pack in the background with small multi-image batches. */
export function startTagging(pack: string, stickers: Sticker[], opts: TagOptions) {
  cancels.get(pack)?.abort();
  const ctrl = new AbortController();
  cancels.set(pack, ctrl);
  const todo = stickers.filter((s) => s.pack_id === pack && (opts.all || !s.tagged));
  const chunks: Sticker[][] = [];
  for (let i = 0; i < todo.length; i += PER_BATCH) chunks.push(todo.slice(i, i + PER_BATCH));
  const batches = chunks.length;
  let job: TagJob = { pack, done: 0, total: todo.length, batch: 0, batches, running: todo.length > 0, error: null };
  set(job);
  if (!batches) {
    cancels.delete(pack);
    return;
  }

  let nextIdx = 0;
  let failed = false;

  const worker = async () => {
    while (!ctrl.signal.aborted && !failed) {
      const idx = nextIdx++;
      if (idx >= batches) break;
      const cells = chunks[idx];
      job = { ...job, batch: Math.max(job.batch, idx + 1) };
      set(job);
      try {
        const items: StickerTagItem[] = [];
        for (const s of cells) {
          if (ctrl.signal.aborted) return;
          try {
            items.push(await renderTagItem(s));
          } catch {
            // Skip unreadable stickers without aborting the rest of the batch.
          }
        }
        if (ctrl.signal.aborted || failed) return;
        if (items.length > 0) {
          await api.tag(pack, {
            items,
            provider_id: opts.provider_id,
            model: opts.model,
            lang: opts.lang,
            overwrite_emoji: opts.overwrite_emoji ?? !!opts.all,
          });
        }
        if (ctrl.signal.aborted || failed) return;
        job = { ...job, done: job.done + cells.length };
        set(job);
      } catch (e) {
        if (ctrl.signal.aborted || failed) return;
        failed = true;
        ctrl.abort();
        job = { ...job, running: false, error: e instanceof Error ? e.message : String(e) };
        set(job);
        return;
      }
    }
  };

  void Promise.all(Array.from({ length: Math.min(CONCURRENCY, batches) }, () => worker())).then(() => {
    if (!failed) set({ ...job, running: false });
    if (cancels.get(pack) === ctrl) cancels.delete(pack);
  });
}

export function stopTagging(pack: string) {
  cancels.get(pack)?.abort();
  cancels.delete(pack);
  const job = jobs.get(pack);
  if (job) set({ ...job, running: false });
}
