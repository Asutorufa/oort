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

/** The highlight.js language of a file name; `null` is plain text. */
export function languageFor(filename: string): string | null {
  const name = filename.toLowerCase();
  if (name === "makefile") return "makefile";
  const dot = name.lastIndexOf(".");
  return (dot >= 0 && LANGUAGES[name.slice(dot + 1)]) || null;
}
