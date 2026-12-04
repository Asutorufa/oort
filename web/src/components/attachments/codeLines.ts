/** What the code preview needs besides React and the highlighter (kept pure, for tests). */

/** The part of HAST that highlighting produces: text and `<span class="hljs-…">`. */
export type HastNode =
  | { type: "text"; value: string }
  | { type: "element"; tagName: string; properties?: { className?: string[] }; children: HastNode[] };

/** Larger files are only downloaded. */
export const MAX_PREVIEW_BYTES = 512 * 1024;
/** Larger files, or ones with a longer line (minified code), are shown without colors. */
export const MAX_HIGHLIGHT_BYTES = 100 * 1024;
export const MAX_HIGHLIGHT_LINE = 5000;

/** The text as it is shown: `\n` line ends, and no empty line after the last one. */
export const displaySource = (text: string) => text.replace(/\r\n?/g, "\n").replace(/\n$/, "");

export const skipHighlight = (source: string, bytes: number) =>
  bytes > MAX_HIGHLIGHT_BYTES || source.split("\n").some((line) => line.length > MAX_HIGHLIGHT_LINE);

/**
 * Cuts a tree at its newlines. An element that spans lines (a block comment, a multi-line
 * string) is repeated on each of them, so every line is complete by itself.
 */
export function splitLines(nodes: HastNode[]): HastNode[][] {
  const lines: HastNode[][] = [[]];
  const add = (node: HastNode) => lines[lines.length - 1].push(node);
  for (const node of nodes) {
    if (node.type === "text") {
      node.value.split("\n").forEach((value, i) => {
        if (i > 0) lines.push([]);
        if (value) add({ type: "text", value });
      });
    } else {
      splitLines(node.children).forEach((children, i) => {
        if (i > 0) lines.push([]);
        if (children.length > 0) add({ ...node, children });
      });
    }
  }
  return lines;
}

const LANGUAGES: Record<string, string> = {
  rs: "rust",
  ts: "typescript",
  mts: "typescript",
  cts: "typescript",
  tsx: "typescript",
  js: "javascript",
  mjs: "javascript",
  cjs: "javascript",
  jsx: "javascript",
  py: "python",
  go: "go",
  java: "java",
  kt: "kotlin",
  kts: "kotlin",
  c: "c",
  h: "c",
  cc: "cpp",
  cpp: "cpp",
  cxx: "cpp",
  hpp: "cpp",
  cs: "csharp",
  rb: "ruby",
  php: "php",
  swift: "swift",
  sh: "bash",
  bash: "bash",
  zsh: "bash",
  sql: "sql",
  json: "json",
  jsonl: "json",
  ndjson: "json",
  yaml: "yaml",
  yml: "yaml",
  toml: "toml",
  ini: "ini",
  cfg: "ini",
  conf: "ini",
  html: "html",
  htm: "html",
  xml: "xml",
  svg: "xml",
  css: "css",
  scss: "scss",
  less: "less",
  md: "markdown",
  markdown: "markdown",
  diff: "diff",
  patch: "diff",
  lua: "lua",
  graphql: "graphql",
};

/** The highlight.js language of a file name or path; `null` is plain text. */
export function languageFor(filename: string): string | null {
  const base = filename.slice(Math.max(filename.lastIndexOf("/"), filename.lastIndexOf("\\")) + 1).toLowerCase();
  if (base === "makefile") return "makefile";
  const dot = base.lastIndexOf(".");
  return (dot >= 0 && LANGUAGES[base.slice(dot + 1)]) || null;
}

export type DiffLineKind = "add" | "del" | "context" | "hunk" | "meta";

export interface DiffLine {
  kind: DiffLineKind;
  prefix: string;
  text: string;
  tokens: HastNode[] | null;
}

/** Splits a unified diff into typed lines, separating the 1-char diff prefix from code text. */
export function parseDiffLines(diff: string): DiffLine[] {
  const raw = displaySource(diff).split("\n");
  const lines: DiffLine[] = [];
  let inHunk = false;
  for (const line of raw) {
    if (line.startsWith("diff ")) {
      inHunk = false;
      lines.push({ kind: "hunk", prefix: "", text: line, tokens: null });
    } else if (line.startsWith("@@")) {
      inHunk = true;
      lines.push({ kind: "hunk", prefix: "", text: line, tokens: null });
    } else if (!inHunk) {
      const kind: DiffLineKind = line.startsWith("---") || line.startsWith("+++") ? "hunk" : "meta";
      lines.push({ kind, prefix: "", text: line, tokens: null });
    } else if (line.startsWith("+")) {
      lines.push({ kind: "add", prefix: "+", text: line.slice(1), tokens: null });
    } else if (line.startsWith("-")) {
      lines.push({ kind: "del", prefix: "-", text: line.slice(1), tokens: null });
    } else if (line.startsWith(" ")) {
      lines.push({ kind: "context", prefix: " ", text: line.slice(1), tokens: null });
    } else {
      lines.push({ kind: "meta", prefix: "", text: line, tokens: null });
    }
  }
  return lines;
}

/**
 * Highlights a unified diff per hunk by running the language grammar on the
 * reconstructed new side (context + additions) and old side (context + deletions)
 * separately so multi-line tokens (comments, strings) stay intact.
 */
export function highlightDiffLines(
  diff: string,
  language: string | null,
  highlightFn: ((source: string, language: string) => HastNode[] | null) | null,
): DiffLine[] {
  const lines = parseDiffLines(diff);
  if (!language || !highlightFn || skipHighlight(diff, diff.length)) return lines;

  let i = 0;
  while (i < lines.length) {
    if (lines[i].kind !== "add" && lines[i].kind !== "del" && lines[i].kind !== "context") {
      i++;
      continue;
    }
    const oldIdx: number[] = [];
    const newIdx: number[] = [];
    let hasDel = false;
    while (
      i < lines.length &&
      (lines[i].kind === "add" || lines[i].kind === "del" || lines[i].kind === "context")
    ) {
      if (lines[i].kind === "del") {
        oldIdx.push(i);
        hasDel = true;
      } else if (lines[i].kind === "add") {
        newIdx.push(i);
      } else {
        oldIdx.push(i);
        newIdx.push(i);
      }
      i++;
    }
    if (newIdx.length > 0) {
      const ast = highlightFn(newIdx.map((idx) => lines[idx].text).join("\n"), language);
      if (ast) {
        const split = splitLines(ast);
        for (let k = 0; k < newIdx.length; k++) {
          lines[newIdx[k]].tokens = split[k] ?? [];
        }
      }
    }
    if (hasDel) {
      const ast = highlightFn(oldIdx.map((idx) => lines[idx].text).join("\n"), language);
      if (ast) {
        const split = splitLines(ast);
        for (let k = 0; k < oldIdx.length; k++) {
          if (lines[oldIdx[k]].kind === "del") {
            lines[oldIdx[k]].tokens = split[k] ?? [];
          }
        }
      }
    }
  }
  return lines;
}
