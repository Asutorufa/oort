/** A fenced code block at the start of a hover text. */
export interface HoverCode {
  /** Language of the fence; empty when it has none. */
  language: string;
  source: string;
}

const FENCE = /^ {0,3}(`{3,}|~{3,})[ \t]*([\w+#.-]*)[^\n`]*$/;
const RULE = /^ {0,3}([-*_])(?:[ \t]*\1){2,}[ \t]*$/;

/**
 * Splits the Markdown of a hover into the code blocks it starts with (the signature, for some
 * servers after the module path) and the documentation. The rules between them are dropped: the
 * card draws its own line there.
 */
export function splitHover(markdown: string): { signature: HoverCode[]; doc: string } {
  const lines = markdown.replace(/\r\n?/g, "\n").split("\n");
  const signature: HoverCode[] = [];
  let at = 0;
  for (;;) {
    while (at < lines.length && (!lines[at].trim() || RULE.test(lines[at]))) at += 1;
    const open = at < lines.length ? FENCE.exec(lines[at]) : null;
    if (!open) break;
    const [, fence, language] = open;
    let end = at + 1;
    while (end < lines.length) {
      const line = lines[end].trim();
      if (line.length >= fence.length && line === fence[0].repeat(line.length)) break;
      end += 1;
    }
    const source = lines.slice(at + 1, end).join("\n").trimEnd();
    if (source) signature.push({ language: language.toLowerCase(), source });
    at = end + 1;
  }
  return { signature, doc: lines.slice(at).join("\n").trimEnd() };
}
