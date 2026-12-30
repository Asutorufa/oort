/**
 * The bundled Mermaid, loaded once on first use, shared by chat blocks, Canvas, Library, and Share.
 *
 * Mermaid uses a global mutable configuration and temporary DOM containers during `render()`.
 * Serializing calls through `renderMermaid()` prevents concurrent renders from clobbering each
 * other's theme variables or colliding on element IDs, and caching compiled SVGs avoids
 * recompilation flicker when switching between previously viewed diagrams.
 */

export type MermaidApi = typeof import("mermaid").default;

export interface MermaidRenderOptions {
  code: string;
  themeVariables: Record<string, unknown>;
  fontFamily?: string;
  /** Optional LRU cache key; when set, successful SVG output is cached under this key. */
  cacheKey?: string;
  idPrefix?: string;
  /** Checked right before entering Mermaid so superseded queued renders are skipped cheaply. */
  isCancelled?: () => boolean;
}

const MAX_SVG_CACHE = 40;
const svgCache = new Map<string, string>();
let mermaidPromise: Promise<MermaidApi> | null = null;
let renderQueue: Promise<void> = Promise.resolve();
let renderSeq = 0;

export function loadMermaid(): Promise<MermaidApi> {
  if (!mermaidPromise) {
    mermaidPromise = import("mermaid").then((m) => m.default);
  }
  return mermaidPromise;
}

/** Deterministic cache key for a compiled Mermaid SVG under a given theme/mode/variant. */
export function mermaidCacheKey(mode: string, theme: string, code: string, variant = "canvas"): string {
  return `${variant}\0${mode}\0${theme}\0${code}`;
}

export function getCachedMermaidSvg(cacheKey: string): string | null {
  const hit = svgCache.get(cacheKey);
  if (hit === undefined) return null;
  // Refresh LRU recency.
  svgCache.delete(cacheKey);
  svgCache.set(cacheKey, hit);
  return hit;
}

function putCachedMermaidSvg(cacheKey: string, svg: string): void {
  svgCache.delete(cacheKey);
  svgCache.set(cacheKey, svg);
  if (svgCache.size > MAX_SVG_CACHE) {
    const oldest = svgCache.keys().next().value;
    if (oldest !== undefined) svgCache.delete(oldest);
  }
}

/** Fast non-cryptographic dual-32-bit FNV-1a hash used for short, stable React keys. */
export function hashString(input: string): string {
  let h1 = 0x811c9dc5;
  let h2 = 0x811c9dc5 ^ 0x9e3779b9;
  for (let i = 0; i < input.length; i++) {
    const c = input.charCodeAt(i);
    h1 ^= c;
    h1 = Math.imul(h1, 0x01000193);
    h2 ^= c + i;
    h2 = Math.imul(h2, 0x01000193);
  }
  return `${(h1 >>> 0).toString(36)}_${(h2 >>> 0).toString(36)}_${input.length.toString(36)}`;
}

export interface MermaidRenderDeps {
  load?: () => Promise<MermaidApi>;
  cleanup?: (renderId: string) => void;
}

function defaultCleanup(renderId: string): void {
  if (typeof document === "undefined") return;
  document.getElementById(`d${renderId}`)?.remove();
  document.getElementById(renderId)?.remove();
}

/**
 * Compiles a Mermaid diagram through a serialized global queue with unique element IDs and
 * optional LRU caching.
 */
export function renderMermaid(options: MermaidRenderOptions, deps?: MermaidRenderDeps): Promise<string> {
  const { code, themeVariables, fontFamily, cacheKey, idPrefix = "oort_mmd", isCancelled } = options;
  if (cacheKey) {
    const hit = getCachedMermaidSvg(cacheKey);
    if (hit !== null) return Promise.resolve(hit);
  }

  const load = deps?.load ?? loadMermaid;
  const cleanup = deps?.cleanup ?? defaultCleanup;

  const task = renderQueue.then(async () => {
    if (isCancelled?.()) return "";
    if (cacheKey) {
      const hit = getCachedMermaidSvg(cacheKey);
      if (hit !== null) return hit;
    }

    const mermaid = await load();
    if (isCancelled?.()) return "";

    const renderId = `${idPrefix}_${++renderSeq}`;
    try {
      mermaid.initialize({
        startOnLoad: false,
        securityLevel: "strict",
        suppressErrorRendering: true,
        theme: "base",
        ...(fontFamily ? { fontFamily } : {}),
        themeVariables,
      });
      await mermaid.parse(code);
      if (isCancelled?.()) return "";
      const { svg } = await mermaid.render(renderId, code);
      if (cacheKey) putCachedMermaidSvg(cacheKey, svg);
      return svg;
    } catch (e) {
      cleanup(renderId);
      throw e;
    }
  });

  // Never let a failed render poison subsequent queued renders.
  renderQueue = task.then(
    () => undefined,
    () => undefined,
  );
  return task;
}

/** Test-only helper to clear the SVG LRU cache between cases. */
export function clearMermaidCache(): void {
  svgCache.clear();
}
