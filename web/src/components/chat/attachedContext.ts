import type { ContextProvider } from "../../api/types";

/** One `<attached_context>` block of a user message (#252). */
export interface AttachedContext {
  provider: string;
  ref: string;
  title: string;
  uri?: string;
  fetchedAt?: string;
  truncated: boolean;
  /** `<provider>:<ref>`, as the Composer sends it. */
  mention: string;
}

const BLOCK = /<attached_context\s+([^>]*)>[\s\S]*?<\/attached_context>\s*/g;
const ATTR = /([a-z_]+)="([^"]*)"/g;

const unescapeAttr = (s: string) =>
  s.replace(/&quot;/g, '"').replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&");

/** Takes the `<attached_context>` blocks out of a user message's text. */
export function parseAttachedContexts(text: string): { contexts: AttachedContext[]; rest: string } {
  const contexts: AttachedContext[] = [];
  const rest = text.replace(BLOCK, (_m, attrs: string) => {
    const a: Record<string, string> = {};
    for (const [, k, v] of attrs.matchAll(ATTR)) a[k] = unescapeAttr(v);
    if (!a.provider || a.ref === undefined) return _m;
    contexts.push({
      provider: a.provider,
      ref: a.ref,
      title: a.title || a.ref,
      uri: a.uri,
      fetchedAt: a.fetched_at,
      truncated: a.truncated === "true",
      mention: `${a.provider}:${a.ref}`,
    });
    return "";
  });
  return { contexts, rest };
}

/** The provider a mention (`gh:pr/248`) belongs to; the longest prefix wins. */
export function contextProviderOf(mention: string, providers: ContextProvider[]): ContextProvider | undefined {
  const m = mention.replace(/^@/, "");
  return providers
    .filter((p) => m.startsWith(`${p.prefix}:`))
    .sort((a, b) => b.prefix.length - a.prefix.length)[0];
}

/** A rough token count for a byte budget (~4 bytes a token). */
export const approxTokens = (text: string) => Math.ceil(new TextEncoder().encode(text).length / 4);

/** An RFC 3339 `fetched_at` for people; the raw text when it does not parse. */
export function fetchedDate(fmt: { date: (ms: number) => string }, at: string | undefined): string {
  if (!at) return "—";
  const ms = Date.parse(at);
  return Number.isNaN(ms) ? at : fmt.date(ms);
}
