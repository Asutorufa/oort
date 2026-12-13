/** The sticker catalog, fetched once and refreshed whenever packs or stickers change (#45). */
import { useSyncExternalStore } from "react";
import { PLUGINS_CHANGED } from "../../api/plugins";
import { STICKERS_CHANGED, stickers as api, type Sticker, type StickerCatalog, type StickerPack } from "../../api/stickers";
import { replaceInline, type StickerRef } from "./markers";

export interface Catalog extends StickerCatalog {
  byKey: Map<string, Sticker>;
  packById: Map<string, StickerPack>;
}

const key = (pack: string, id: string) => `${pack}/${id}`;

let current: Catalog | null = null;
let loading: Promise<void> | null = null;
const listeners = new Set<() => void>();

function build(c: StickerCatalog): Catalog {
  return {
    ...c,
    byKey: new Map(c.stickers.map((s) => [key(s.pack_id, s.id), s])),
    packById: new Map(c.packs.map((p) => [p.id, p])),
  };
}

export function refreshStickers(): Promise<void> {
  loading = api
    .catalog()
    .then((c) => {
      current = build(c);
      for (const l of listeners) l();
    })
    .catch(() => {
      // Keep what we had; the next change event tries again.
    })
    .finally(() => {
      loading = null;
    });
  return loading;
}

if (typeof window !== "undefined") {
  window.addEventListener(STICKERS_CHANGED, () => void refreshStickers());
  // Plugins bring packs along.
  window.addEventListener(PLUGINS_CHANGED, () => current && void refreshStickers());
  // Packs also change elsewhere (another tab, the assistant's sticker tools).
  document.addEventListener("visibilitychange", () => document.visibilityState === "visible" && current && void refreshStickers());
}

let lastMiss = 0;
/** An unknown sticker may be one made a moment ago: look again, at most every 10 s. */
export function refreshForMissing() {
  const now = Date.now();
  if (loading || now - lastMiss < 10_000) return;
  lastMiss = now;
  void refreshStickers();
}

function subscribe(l: () => void) {
  listeners.add(l);
  if (!current && !loading) void refreshStickers();
  return () => listeners.delete(l);
}

/** The catalog, or `null` until it has loaded. */
export function useStickerCatalog(): Catalog | null {
  return useSyncExternalStore(subscribe, () => current);
}

export const stickerCatalog = () => current;

export const findSticker = (c: Catalog | null, r: StickerRef) => c?.byKey.get(key(r.pack, r.id)) ?? null;

/** `[label]` for excerpts and titles: label, else the words in it, emoji or id. */
export function labelOf(s: Sticker): string {
  return `[${s.label || s.text || s.emoji || s.id}]`;
}

/** `[label]` of a reference, or `null` when unknown. */
export function refLabel(c: Catalog | null, r: StickerRef): string | null {
  const s = findSticker(c, r);
  return s ? labelOf(s) : null;
}

/** An excerpt with its sticker markers as `[label]` (sidebar, search results). */
export function stickerExcerpt(c: Catalog | null, text: string): string {
  if (!text.includes("[sticker:")) return text;
  return replaceInline(text, (r) => refLabel(c, r) ?? "[sticker]");
}

/** `stickerExcerpt` bound to the live catalog. */
export function useStickerExcerpt(): (text: string) => string {
  const c = useStickerCatalog();
  return (text) => stickerExcerpt(c, text);
}
