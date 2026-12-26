/** Chat stickers (#45): packs, search, import/export, tagging. */

import { ApiError, request } from "./client";

export type StickerFormat = "png" | "webp" | "gif" | "webm" | "tgs";

export interface StickerPack {
  id: string;
  name: string;
  version: string;
  builtin: boolean;
  /** The plugin it came with. */
  plugin_id: string | null;
  /** The Telegram sticker set name when imported from Telegram. */
  telegram_set: string | null;
  /** False while that plugin is off. */
  available: boolean;
  enabled: boolean;
  ai_enabled: boolean;
  position: number;
  sticker_count: number;
  tagged_count: number;
  created_at: number;
  updated_at: number;
}

export interface Sticker {
  pack_id: string;
  id: string;
  file: string;
  format: StickerFormat;
  label: string;
  emoji: string;
  text: string;
  mood: string[];
  when: string;
  tagged: boolean;
  starred: boolean;
  position: number;
  use_count: number;
  last_used_at: number | null;
  updated_at: number;
}

export interface StickerCatalog {
  packs: StickerPack[];
  stickers: Sticker[];
}

export interface StickerEdit {
  label?: string;
  emoji?: string;
  text?: string;
  mood?: string[];
  when?: string;
  starred?: boolean;
  tagged?: boolean;
}

export interface StickerSettings {
  /** Masked when set. */
  telegram_bot_token: string | null;
}

export interface StickerSyncResult {
  pack: StickerPack;
  added: number;
  removed: number;
}

export interface StickerTagItem {
  id: string;
  image: string;
  animated?: boolean;
  frames?: number;
}

export interface StickerTagRequest {
  items?: StickerTagItem[];
  image?: string;
  stickers?: string[];
  provider_id?: string;
  model?: string;
  lang?: string;
  overwrite_emoji?: boolean;
}

/** Dispatched on `window` whenever packs or stickers change. */
export const STICKERS_CHANGED = "oort:stickers-changed";
const changed = () => window.dispatchEvent(new Event(STICKERS_CHANGED));

const seg = encodeURIComponent;

async function upload(path: string, form: FormData): Promise<StickerPack> {
  const res = await fetch(`/api${path}`, { method: "POST", body: form });
  if (!res.ok) {
    const err = await res.json().catch(() => ({ error: res.statusText }));
    throw new ApiError(err.error ?? `HTTP ${res.status}`, res.status);
  }
  return res.json();
}

export const stickers = {
  catalog: () => request<StickerCatalog>("GET", "/stickers"),
  search: (q: string, limit = 48) =>
    request<Sticker[]>("GET", `/stickers/search?q=${seg(q)}&limit=${limit}`),
  settings: () => request<StickerSettings>("GET", "/stickers/settings"),
  saveSettings: (s: StickerSettings) => request<StickerSettings>("PUT", "/stickers/settings", s),
  /** One `.zip`, or loose sticker files (with or without `pack.toml`). */
  importFiles: async (files: File[], opts: { replace?: boolean; name?: string } = {}) => {
    const form = new FormData();
    for (const f of files) form.append("files", f, f.name);
    const q = new URLSearchParams();
    if (opts.replace) q.set("replace", "1");
    if (opts.name) q.set("name", opts.name);
    const pack = await upload(`/stickers/packs/import${q.size ? `?${q}` : ""}`, form);
    changed();
    return pack;
  },
  importTelegram: async (body: { url: string; token?: string; save_token?: boolean; replace?: boolean }) => {
    const pack = await request<StickerPack>("POST", "/stickers/packs/import/telegram", body);
    changed();
    return pack;
  },
  syncTelegram: async (id: string, body?: { url?: string; token?: string; save_token?: boolean }) => {
    const res = await request<StickerSyncResult>("POST", `/stickers/packs/${seg(id)}/sync`, body ?? {});
    changed();
    return res;
  },
  updatePack: async (id: string, patch: { enabled?: boolean; ai_enabled?: boolean }) => {
    const pack = await request<StickerPack>("PATCH", `/stickers/packs/${seg(id)}`, patch);
    changed();
    return pack;
  },
  removePack: async (id: string) => {
    await request<void>("DELETE", `/stickers/packs/${seg(id)}`);
    changed();
  },
  exportUrl: (id: string) => `/api/stickers/packs/${seg(id)}/export`,
  tag: async (pack: string, body: StickerTagRequest) => {
    const out = await request<Sticker[]>("POST", `/stickers/packs/${seg(pack)}/tag`, body);
    changed();
    return out;
  },
  update: async (pack: string, id: string, edit: StickerEdit) => {
    const out = await request<Sticker>("PATCH", `/stickers/${seg(pack)}/${seg(id)}`, edit);
    changed();
    return out;
  },
  recordUse: (pack: string, id: string) => request<void>("POST", `/stickers/${seg(pack)}/${seg(id)}/use`),
};

/** The media URL of a sticker (`v` busts the cache after an edit). */
export const stickerUrl = (s: Pick<Sticker, "pack_id" | "id" | "updated_at">) =>
  `/api/stickers/${seg(s.pack_id)}/${seg(s.id)}/file?v=${s.updated_at}`;
