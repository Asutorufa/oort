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

/** Equal for the same address however much of it is escaped: the renderer escapes what it draws. */
export function imageKey(url: string): string {
  try {
    return decodeURI(url);
  } catch {
    return url;
  }
}

/** What to call an image: its description, else the name of its file. */
export function imageName({ url, alt }: MarkdownImage): string | undefined {
  return alt || imageKey(url.split(/[?#]/)[0]).split("/").pop() || undefined;
}
