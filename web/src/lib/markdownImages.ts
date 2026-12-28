/** The images written into Markdown, for the gallery of a chat. */

export interface MarkdownImage {
  url: string;
  alt: string;
}

const FENCE = /^([ >]*)(`{3,}|~{3,})[^\n`]*$(?:\n[\s\S]*?^[ >]*\2[`~]*[ \t]*$|[\s\S]*)/gm;
/** Ends within its paragraph, like the backticks that close it. */
const CODE = /(?<!`)(`+)(?!`)(?:(?!\n[ \t]*\n)[\s\S])*?(?<!`)\1(?!`)/g;
const ALT = String.raw`!\[((?:\\.|[^[\]\\]|\[[^[\]]*\])*)\]`;
const TITLE = String.raw`(?:"[^"]*"|'[^']*'|\([^)]*\))`;
const IMAGE = new RegExp(String.raw`(?<!\\)${ALT}\(\s*(?:<([^<>\n]*)>|((?:\\.|[^\s()\\]|\([^\s()]*\))+))(?:\s+${TITLE})?\s*\)(?!\]\()`, "g");

const plain = (s: string) => s.replace(/\\([!-/:-@[-`{-~])/g, "$1").replace(/&amp;/g, "&");

/**
 * The images of `text` in order, without those that are links: a click follows the link. A small
 * scan and no parser, which would come with the first load; the few forms it does not know
 * (references, raw HTML) still open on their own.
 */
export function markdownImages(text: string): MarkdownImage[] {
  if (!text.includes("![")) return [];
  const prose = text.replace(FENCE, "\n").replace(CODE, " ");
  return [...prose.matchAll(IMAGE)].flatMap(([, alt, quoted, bare]) => {
    const url = plain(quoted ?? bare ?? "");
    // The renderer drops every other scheme.
    return url && (/^https?:/i.test(url) || !/^[a-z][a-z\d+.-]*:/i.test(url)) ? [{ url, alt: plain(alt).trim() }] : [];
  });
}

const ATTACHMENT_HREF = /^\/api\/attachments\/[^/?#]+(?:[?#].*)?$/;

/** Whether `href` points at an attachment hosted by this Oort server. */
export function isAttachmentHref(href: string | undefined): href is string {
  return typeof href === "string" && ATTACHMENT_HREF.test(href) && !href.includes("..");
}

/**
 * Ensures a same-origin `/api/attachments/<id>` link carries `inline=1` so opening it in a
 * browser tab previews safe media (images, PDF, audio, video) instead of forcing a download.
 */
export function inlineAttachmentHref(href: string): string {
  if (!isAttachmentHref(href)) return href;
  const hashAt = href.indexOf("#");
  const withoutHash = hashAt >= 0 ? href.slice(0, hashAt) : href;
  const hash = hashAt >= 0 ? href.slice(hashAt) : "";
  const queryAt = withoutHash.indexOf("?");
  if (queryAt < 0) return `${withoutHash}?inline=1${hash}`;
  const path = withoutHash.slice(0, queryAt);
  const params = new URLSearchParams(withoutHash.slice(queryAt + 1));
  if (params.get("inline") === "1") return href;
  params.set("inline", "1");
  return `${path}?${params.toString()}${hash}`;
}

/** Strips `inline` query parameter and hash from an attachment URL for deduplication and downloads. */
export function attachmentBaseUrl(url: string): string {
  if (!isAttachmentHref(url)) return url;
  const [withoutHash] = url.split("#", 1);
  const queryAt = withoutHash.indexOf("?");
  if (queryAt < 0) return withoutHash;
  const path = withoutHash.slice(0, queryAt);
  const params = new URLSearchParams(withoutHash.slice(queryAt + 1));
  params.delete("inline");
  const rest = params.toString();
  return rest ? `${path}?${rest}` : path;
}

/** Equal for the same address however much of it is escaped: the renderer escapes what it draws. */
export function imageKey(url: string): string {
  const normalized = attachmentBaseUrl(url);
  try {
    return decodeURI(normalized);
  } catch {
    return normalized;
  }
}

/** What to call an image: its description, else the name of its file. */
export function imageName({ url, alt }: MarkdownImage): string | undefined {
  return alt || imageKey(url.split(/[?#]/)[0]).split("/").pop() || undefined;
}
