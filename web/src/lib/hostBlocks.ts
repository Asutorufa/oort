/** The blocks Oort itself puts into user messages: mode notices (#201) and handoffs (#200). */

export interface HandoffBlock {
  kind: "context" | "return";
  /** The session at the other end. */
  from: string;
  attrs: Record<string, string>;
  body: string;
}

const MODE_BLOCK = /<session_mode\b[^>]*>[\s\S]*?<\/session_mode>\s*/g;
const HANDOFF_BLOCK = /<handoff_(context|return)\b([^>]*)>\n?([\s\S]*?)\n?<\/handoff_\1>\s*/;

const unescape = (s: string) => s.replace(/&quot;/g, '"').replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&");

/** `key="value"` pairs. */
export function attributes(s: string): Record<string, string> {
  return Object.fromEntries([...s.matchAll(/([\w-]+)="([^"]*)"/g)].map((m) => [m[1], unescape(m[2])]));
}

export function splitHostBlocks(text: string): { handoff: HandoffBlock | null; rest: string } {
  let rest = text.replace(MODE_BLOCK, "");
  let handoff: HandoffBlock | null = null;
  const m = HANDOFF_BLOCK.exec(rest);
  if (m) {
    const attrs = attributes(m[2]);
    handoff = { kind: m[1] as HandoffBlock["kind"], from: attrs.from ?? "", attrs, body: m[3].trim() };
    rest = rest.slice(0, m.index) + rest.slice(m.index + m[0].length);
  }
  return { handoff, rest: rest.trim() };
}

/** The content and attributes of `<name …>…</name>` in a handoff's body. */
export function element(body: string, name: string): { text: string; attrs: Record<string, string> } | null {
  const m = new RegExp(`<${name}\\b([^>]*)>([\\s\\S]*?)</${name}>`).exec(body);
  return m && { text: m[2].trim(), attrs: attributes(m[1]) };
}

const WIDE = /[\u1100-\u11ff\u2e80-\u9fff\uac00-\ud7af\uf900-\ufaff\uff00-\uffef\u{20000}-\u{3ffff}]/u;

/** The same rough count the server makes (`oort_agent::breakdown::estimate_tokens`). */
export function estimateTokens(text: string): number {
  let quarters = 0;
  for (const ch of text) quarters += ch.codePointAt(0)! < 0x80 ? 1 : WIDE.test(ch) ? 4 : 2;
  return Math.ceil(quarters / 4);
}
