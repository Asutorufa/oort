/** Animated avatar packs of bots (#328): the pure parts, so `node --test` can run them. */

export const CLIPS = ["idle", "thinking", "working", "done"] as const;
/** What a bot's figure is doing. */
export type Clip = (typeof CLIPS)[number];
export type PackSlot = "anchor" | Clip;
export const SLOTS: readonly PackSlot[] = ["anchor", ...CLIPS];

export interface PackState {
  media: string;
  mime: string;
  loop: boolean;
  duration_ms: number | null;
  fallback: string | null;
}

export interface PackManifest {
  version: number;
  anchor: string;
  /** `transparent`, `solid` or a hex color. */
  background: string;
  theme_hint: "light" | "dark" | null;
  states: Partial<Record<Clip, PackState>>;
  /** The one Oort came with, which cannot be cleared. */
  builtin?: true;
}

/** What the server takes (`bots/avatar/manifest.rs`). */
export const MAX_SLOT_BYTES = 4 * 1024 * 1024;
export const MAX_PACK_BYTES = 16 * 1024 * 1024;
const STILL = ".png,.jpg,.jpeg,.webp";
export const acceptOf = (slot: PackSlot) => (slot === "anchor" ? STILL : `${STILL},.gif,.webm,.mp4`);

const base = (id: string) => `/api/bots/${encodeURIComponent(id)}/avatar`;

/** A file of a pack. With a version browsers keep it for good; without one they ask each time. */
export const packFileUrl = (id: string, file: string, version: string | null | undefined) =>
  `${base(id)}/${encodeURIComponent(file)}${version ? `?v=${encodeURIComponent(version)}` : ""}`;

/** Whether an avatar is the still picture of the bot's own pack. */
export const usesPack = (id: string, kind: string | null | undefined, ref: string | null | undefined) => kind === "image" && ref?.trim().split(/[?#]/)[0] === `${base(id)}/anchor`;

/** A bot of the user's own; those of plugins (`plugin:…`) are written anew by their plugin. */
export const canHavePack = (id: string) => /^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$/.test(id);

export interface Shown {
  file: string;
  video: boolean;
  loop: boolean;
}

/** What to show for `clip`: its file, else that of `idle`, else the still picture (`null`). `broken`: files that did not play. */
export function clipOf(m: PackManifest, clip: Clip, broken: ReadonlySet<string> = new Set()): Shown | null {
  for (const c of [clip, "idle"] as const) {
    const s = m.states[c];
    if (s && !broken.has(s.media)) return { file: s.media, video: s.mime.startsWith("video/"), loop: s.loop };
  }
  return null;
}
