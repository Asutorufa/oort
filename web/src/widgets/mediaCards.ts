/** `media_cards` data read without trusting it: only real web addresses and Oort's own attachments. */
// Kept free of imports so node --test runs it as it is.
type Obj = Record<string, unknown>;
const isObj = (v: unknown): v is Obj => !!v && typeof v === "object" && !Array.isArray(v);
const str = (v: unknown): string => (typeof v === "string" ? v : typeof v === "number" ? String(v) : "");

export interface MediaItem {
  title: string;
  subtitle?: string;
  description?: string;
  image?: string;
  url?: string;
  badge?: string;
}

const web = (s: string) => /^https?:\/\/[^\s/]+/i.test(s);

/** An image the card may load: http(s), or `/api/attachments/...` of this server. */
export const safeImage = (s: string): string | undefined => {
  const v = s.trim();
  if (web(v)) return v;
  return v.startsWith("/api/attachments/") && !v.includes("..") && !v.slice(1).includes("//") ? v : undefined;
};

/** A link the card may open: http(s) only. */
export const safeLink = (s: string): string | undefined => (web(s.trim()) ? s.trim() : undefined);

const opt = (v: unknown) => str(v).trim() || undefined;

export function mediaItems(v: unknown): MediaItem[] {
  if (!Array.isArray(v)) return [];
  return v.flatMap((x): MediaItem[] => {
    if (!isObj(x)) return [];
    const title = str(x.title).trim();
    if (!title) return [];
    return [
      {
        title,
        subtitle: opt(x.subtitle),
        description: opt(x.description),
        image: safeImage(str(x.image_url)),
        url: safeLink(str(x.url)),
        badge: opt(x.badge),
      },
    ];
  });
}

export const mediaLayout = (v: unknown): "list" | "grid" => (v === "grid" ? "grid" : "list");
