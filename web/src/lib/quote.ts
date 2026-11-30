/**
 * Quoted excerpts. They are sent as ordinary Markdown blockquotes in front of the message, so
 * history, search, export and every provider understand them without any special support.
 */
export interface Quote {
  id: number;
  /** Markdown of the excerpt, without the `>` markers. */
  text: string;
}

export const MAX_QUOTES = 3;
export const MAX_QUOTE_CHARS = 4000;

// Starts from the clock: quotes restored after a reload keep their ids.
let lastId = Date.now();
export const newQuote = (text: string): Quote => ({ id: ++lastId, text: capQuote(text) });

/** Trims, cuts very long excerpts and closes a code fence the cut left open. */
export function capQuote(text: string): string {
  const trimmed = text.replace(/^(?:[ \t]*\n)+/, "").trimEnd();
  if (trimmed.length <= MAX_QUOTE_CHARS) return trimmed;
  const cut = `${trimmed.slice(0, MAX_QUOTE_CHARS).trimEnd()}…`;
  let open: string | null = null;
  for (const line of cut.split("\n")) {
    const fence = /^\s*(`{3,})/.exec(line)?.[1];
    if (!fence) continue;
    if (open === null) open = fence;
    else if (fence.length >= open.length) open = null;
  }
  return open ? `${cut}\n${open}` : cut;
}

/** The language of a quote that is a code block (`""` when untagged), else `null`. */
export const quoteLang = (text: string): string | null => /^`{3,}([^`\n]*)\n/.exec(text)?.[1].trim() ?? null;

const blockquote = (text: string) =>
  text
    .split("\n")
    .map((line) => (line ? `> ${line}` : ">"))
    .join("\n");

/** The message to send: each quote as its own blockquote, then what the user typed. */
export const withQuotes = (quotes: { text: string }[], body: string) =>
  [...quotes.map((q) => blockquote(q.text)), body].filter(Boolean).join("\n\n");

/** Splits the leading blockquotes off a user message. */
export function splitQuotes(message: string): { quotes: string[]; body: string } {
  const lines = message.split("\n");
  const quotes: string[] = [];
  let i = 0;
  while (lines[i]?.startsWith(">")) {
    const block: string[] = [];
    while (lines[i]?.startsWith(">")) block.push(lines[i++].replace(/^> ?/, ""));
    quotes.push(block.join("\n"));
    while (lines[i]?.trim() === "") i++;
  }
  return { quotes, body: lines.slice(i).join("\n") };
}
