/**
 * Bot avatar pictures (#256): the pure parts (crop, size, accepted refs, one emoji) so `node
 * --test` can run them; `fileToAvatar` does the canvas work in the browser.
 */

/** Pictures are stored at most this wide and tall. */
export const AVATAR_PX = 256;
/** The server refuses larger `avatar_ref`s (`bots::MAX_AVATAR_REF`). */
export const MAX_AVATAR_REF = 192 * 1024;
export const AVATAR_ACCEPT = "image/png,image/jpeg,image/webp,image/gif";

/** The centred square of a `w`×`h` picture, and the size it is drawn at. */
export function cropSquare(w: number, h: number, max = AVATAR_PX): { sx: number; sy: number; side: number; out: number } {
  const side = Math.min(w, h);
  return { sx: Math.floor((w - side) / 2), sy: Math.floor((h - side) / 2), side, out: Math.max(1, Math.min(max, side)) };
}

const DATA = ["data:image/png;base64,", "data:image/jpeg;base64,", "data:image/webp;base64,", "data:image/gif;base64,"];

/** What the server accepts as an image avatar: an http(s) URL, an /api/ path or a raster data URL. */
export function acceptedImageRef(ref: string): boolean {
  const r = ref.trim();
  if (!r || r.length > MAX_AVATAR_REF) return false;
  const lower = r.slice(0, 32).toLowerCase();
  const data = DATA.find((p) => lower.startsWith(p));
  if (data) return /^[A-Za-z0-9+/=]+$/.test(r.slice(data.length));
  if (!/^(https?:\/\/|\/api\/)/i.test(r)) return false;
  return !/[\s"'<>`\\]/.test(r);
}

/** The first character as a person sees it (one emoji, flags and families included). */
export function firstGrapheme(text: string): string {
  const s = text.trim();
  if (!s) return "";
  const Seg = (Intl as unknown as { Segmenter?: new (l?: string, o?: { granularity: "grapheme" }) => { segment: (s: string) => Iterable<{ segment: string }> } }).Segmenter;
  if (Seg) for (const { segment } of new Seg(undefined, { granularity: "grapheme" }).segment(s)) return segment;
  return [...s][0] ?? "";
}

export type AvatarError = "type" | "read" | "too_large";

/** The picture at an address of this server, as a data URL that needs nothing there. */
export async function portableAvatar(ref: string): Promise<string> {
  const res = await fetch(ref);
  if (!res.ok) throw new Error("read" satisfies AvatarError);
  const blob = await res.blob();
  return fileToAvatar(new File([blob], "avatar", { type: blob.type }));
}

/**
 * A picked file as a small square data URL: the centred square, scaled to at most 256 px, as WebP
 * (PNG or JPEG where the browser cannot encode WebP), smaller and smaller until it fits.
 */
export async function fileToAvatar(file: File): Promise<string> {
  if (!AVATAR_ACCEPT.split(",").includes(file.type)) throw new Error("type" satisfies AvatarError);
  let bitmap: ImageBitmap;
  try {
    bitmap = await createImageBitmap(file);
  } catch {
    throw new Error("read" satisfies AvatarError);
  }
  const { sx, sy, side, out } = cropSquare(bitmap.width, bitmap.height);
  const canvas = document.createElement("canvas");
  canvas.width = out;
  canvas.height = out;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("read" satisfies AvatarError);
  ctx.imageSmoothingQuality = "high";
  ctx.drawImage(bitmap, sx, sy, side, side, 0, 0, out, out);
  bitmap.close();
  for (const [type, quality] of [["image/webp", 0.86], ["image/webp", 0.7], ["image/jpeg", 0.8], ["image/png", undefined], ["image/jpeg", 0.6]] as const) {
    const url = canvas.toDataURL(type, quality);
    // A browser that cannot encode the type falls back to PNG: only keep what was asked for.
    if (!url.startsWith(`data:${type};`)) continue;
    if (url.length <= MAX_AVATAR_REF) return url;
  }
  throw new Error("too_large" satisfies AvatarError);
}
