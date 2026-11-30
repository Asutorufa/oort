/**
 * Models often list a calculator's results as Markdown bullets ("- MRR：**¥{{ mrr }}**"). A list
 * whose every item is such a computed line is shown as figures instead.
 */
export type Segment = { kind: "text"; text: string } | { kind: "stats"; items: { label: string; value: string }[] };

const BULLET = /^ {0,3}[-*+] +(.*)$/;
/** `label: value` where the value holds an expression and the label does not. */
const STAT = /^([^:：{}]{1,40})[:：]\s*(.*\{\{[^{}]+\}\}.*)$/;
const plain = (s: string) => s.replace(/\*\*|__|`/g, "").trim();

export function statSegments(source: string): Segment[] {
  const out: Segment[] = [];
  const text: string[] = [];
  const flush = () => {
    if (text.join("").trim()) out.push({ kind: "text", text: text.join("\n") });
    text.length = 0;
  };
  const lines = source.split("\n");
  let fenced = false;
  for (let i = 0; i < lines.length; i++) {
    if (/^ {0,3}(```|~~~)/.test(lines[i])) fenced = !fenced;
    if (fenced || !BULLET.test(lines[i])) {
      text.push(lines[i]);
      continue;
    }
    // The whole list, with any indented continuation, decides together.
    let end = i;
    while (end < lines.length && (BULLET.test(lines[end]) || /^\s+\S/.test(lines[end]))) end++;
    const items = lines.slice(i, end).map((line) => STAT.exec(plain(BULLET.exec(line)?.[1] ?? "")));
    if (items.every((m) => m && m[2].length <= 60)) {
      flush();
      out.push({ kind: "stats", items: items.map((m) => ({ label: m![1].trim(), value: m![2].trim() })) });
    } else text.push(...lines.slice(i, end));
    i = end - 1;
  }
  flush();
  return out;
}
