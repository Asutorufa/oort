import type { Citation, ContentPart } from "../../api/types";

export interface CitationGroup {
  domain: string;
  items: Citation[];
}

export function citationDomain(c: Pick<Citation, "url" | "domain">): string {
  const explicit = c.domain?.trim();
  if (explicit) return explicit;
  try {
    return new URL(c.url).hostname.replace(/^www\./, "");
  } catch {
    return c.url;
  }
}

/** Secondary label for a citation pill: prefers title, falling back to a concise URL path hint. */
export function citationSubtitle(c: Citation): string | null {
  const domain = citationDomain(c);
  const title = c.title?.trim();
  if (title && title !== domain) return title;
  try {
    const parsed = new URL(c.url);
    const rawPath = decodeURIComponent(parsed.pathname).replace(/\/+$/, "");
    if (!rawPath || rawPath === "/") return null;
    const hint = parsed.search ? `${rawPath}${parsed.search}` : rawPath;
    return hint.length > 48 ? `${hint.slice(0, 47)}…` : hint;
  } catch {
    return null;
  }
}

/** Deduplicate citations by trimmed URL, preserving first-seen order and backfilling richer metadata. */
export function dedupeCitations(citations: readonly Citation[]): Citation[] {
  const byUrl = new Map<string, number>();
  const out: Citation[] = [];
  for (const c of citations) {
    const url = c.url?.trim();
    if (!url) continue;
    const existingIdx = byUrl.get(url);
    if (existingIdx !== undefined) {
      const prev = out[existingIdx];
      out[existingIdx] = {
        url,
        title: prev.title?.trim() ? prev.title : c.title,
        snippet: prev.snippet?.trim() ? prev.snippet : c.snippet,
        domain: prev.domain?.trim() ? prev.domain : c.domain,
      };
      continue;
    }
    byUrl.set(url, out.length);
    out.push({ ...c, url });
  }
  return out;
}

/** Group deduplicated citations by domain in first-seen order. */
export function groupCitationsByDomain(citations: readonly Citation[]): CitationGroup[] {
  const deduped = dedupeCitations(citations);
  const byDomain = new Map<string, CitationGroup>();
  const groups: CitationGroup[] = [];
  for (const c of deduped) {
    const domain = citationDomain(c);
    let group = byDomain.get(domain);
    if (!group) {
      group = { domain, items: [] };
      byDomain.set(domain, group);
      groups.push(group);
    }
    group.items.push(c);
  }
  return groups;
}

/** Collect and deduplicate all citations across every assistant step in a turn. */
export function collectTurnCitations(
  msgs: readonly { role: string; content: readonly ContentPart[] }[],
): Citation[] {
  const all: Citation[] = [];
  for (const m of msgs) {
    if (m.role !== "assistant") continue;
    for (const p of m.content) {
      if (p.kind === "text" && p.citations && p.citations.length > 0) {
        all.push(...p.citations);
      }
    }
  }
  return dedupeCitations(all);
}

/**
 * Extract structured URL sources from a server tool's `input` payload (e.g. OpenAI / GLM
 * Responses API `web_search_call` `action.sources`), returning the remaining input fields
 * separately so the tool card does not duplicate the sources array in raw JSON.
 */
export function extractServerToolSources(input: unknown): {
  sources: Citation[];
  restInput: Record<string, unknown> | null;
} {
  if (!input || typeof input !== "object" || Array.isArray(input)) {
    return { sources: [], restInput: null };
  }
  const obj = input as Record<string, unknown>;
  if (!Array.isArray(obj.sources)) {
    return { sources: [], restInput: null };
  }
  const parsed: Citation[] = [];
  for (const raw of obj.sources) {
    if (!raw || typeof raw !== "object") continue;
    const rec = raw as Record<string, unknown>;
    const rawUrl = typeof rec.url === "string" ? rec.url : typeof rec.link === "string" ? rec.link : "";
    const url = rawUrl.trim();
    if (!url) continue;
    const title = typeof rec.title === "string" ? rec.title.trim() : "";
    const rawSnippet = typeof rec.snippet === "string" ? rec.snippet : typeof rec.content === "string" ? rec.content : "";
    const snippet = rawSnippet.trim() || undefined;
    const domain = typeof rec.domain === "string" && rec.domain.trim() ? rec.domain.trim() : undefined;
    parsed.push({ url, title, snippet, domain });
  }
  const sources = dedupeCitations(parsed);
  if (sources.length === 0) {
    return { sources: [], restInput: null };
  }
  const restEntries = Object.entries(obj).filter(([k]) => k !== "sources");
  const restInput = restEntries.length > 0 ? Object.fromEntries(restEntries) : null;
  return { sources, restInput };
}
