/**
 * Reads the browser's selection inside the thread as Markdown, keeping code and math intact.
 *
 * Messages are marked `data-quote-message`; the parts of them that may be quoted are marked
 * `data-quote-content`. Controls and labels around them are left out.
 */
import { capQuote } from "./quote";

export interface Selected {
  /** Markdown of the selection. */
  text: string;
  /** The message's text around the selection, as context for a side ask. */
  excerpt: string;
  rect: DOMRect;
}

const SKIP = "button, textarea, input, svg, .msg-actions, .code-head, .katex-html";
const BLOCKS = new Set(["P", "DIV", "UL", "OL", "TABLE", "BLOCKQUOTE", "H1", "H2", "H3", "H4", "H5", "H6", "HR"]);
const EXCERPT_BEFORE = 1500;
const EXCERPT_CHARS = 4000;

const elementOf = (node: Node) => (node.nodeType === Node.ELEMENT_NODE ? (node as Element) : node.parentElement);

function sliceOf(node: Text, range: Range) {
  return node.data.slice(node === range.startContainer ? range.startOffset : 0, node === range.endContainer ? range.endOffset : undefined);
}

/**
 * The one message holding every selected character, or `null` when the selection reaches into a
 * second message or holds nothing quotable. (A triple click often ends at the start of the next
 * element, so the end points alone say too little.)
 */
function messageOf(range: Range): Element | null {
  const root = range.commonAncestorContainer;
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  let node: Node | null = root.nodeType === Node.TEXT_NODE ? root : walker.nextNode();
  let message: Element | null = null;
  let quotable = false;
  for (; node; node = walker.nextNode()) {
    if (!range.intersectsNode(node) || !sliceOf(node as Text, range).trim()) continue;
    const parent = node.parentElement;
    const own = parent?.closest("[data-quote-message]");
    if (!own || (message && own !== message)) return null;
    message = own;
    quotable ||= !!parent?.closest("[data-quote-content]") && !parent.closest(SKIP);
  }
  return quotable ? message : null;
}

/** `kept` holds text whose whitespace must survive the tidying at the end. */
function walk(node: Node, range: Range, verbatim: boolean, kept: string[]): string {
  if (!range.intersectsNode(node)) return "";
  if (node.nodeType === Node.TEXT_NODE) {
    if (!node.parentElement?.closest("[data-quote-content]")) return "";
    const text = sliceOf(node as Text, range);
    return verbatim ? text : text.replace(/\s+/g, " ");
  }
  if (node.nodeType !== Node.ELEMENT_NODE) return "";
  const el = node as Element;
  if (el.matches(SKIP)) return "";
  const keep = (text: string) => `\uE000${kept.push(text) - 1}\uE001`;
  const children = (raw = verbatim) => [...el.childNodes].map((c) => walk(c, range, raw, kept)).join("");

  if (el.matches(".katex")) {
    const tex = el.querySelector("annotation")?.textContent?.trim();
    return tex && el.closest("[data-quote-content]") ? keep(`$$${tex}$$`) : "";
  }
  if (el.tagName === "BR") return "\n";
  if (el.matches("pre, .result-line")) {
    const code = children(true).replace(/^\n+|\n+$/g, "");
    if (!code.trim()) return "";
    const lang = /language-(\S+)/.exec(el.querySelector("code")?.className ?? "")?.[1] ?? "";
    const longest = Math.max(2, ...(code.match(/`+/g) ?? []).map((run) => run.length));
    const fence = "`".repeat(longest + 1);
    return `\n\n${keep(`${fence}${lang}\n${code}\n${fence}`)}\n\n`;
  }
  if (verbatim) return children();
  if (el.matches(".plain")) return keep(children(true));
  if (el.tagName === "CODE") {
    const code = children(true);
    if (!code) return "";
    const tick = code.includes("`") ? "`` " : "`";
    return keep(`${tick}${code}${[...tick].reverse().join("")}`);
  }

  const inner = children();
  if (!inner.trim()) return inner;
  if (el.tagName === "LI") {
    const list = el.parentElement;
    const mark = list?.tagName === "OL" ? `${Number(list.getAttribute("start") ?? 1) + [...list.children].indexOf(el)}.` : "-";
    return `\n${mark} ${inner.trim()}`;
  }
  if (el.tagName === "TR") return `\n${inner.trim().replace(/ \|$/, "")}`;
  if (el.tagName === "TD" || el.tagName === "TH") return `${inner.trim()} | `;
  return BLOCKS.has(el.tagName) ? `\n\n${inner}\n\n` : inner;
}

function markdownOf(range: Range): string {
  const common = elementOf(range.commonAncestorContainer)!;
  // A selection within code or math is still code or math.
  const top = common.closest(".katex") ?? common.closest("pre, .result-line") ?? common.closest("code, .plain") ?? common;
  const kept: string[] = [];
  const tidy = walk(top, range, false, kept)
    .replace(/[ \t]*\n[ \t]*/g, "\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
  const restore = (text: string): string => text.replace(/\uE000(\d+)\uE001/g, (_m, i: string) => restore(kept[Number(i)]));
  return capQuote(restore(tidy));
}

function excerptOf(message: Element, selected: string): string {
  const all = [...message.querySelectorAll("[data-quote-content]")].map((el) => el.textContent ?? "").join("\n\n");
  const at = Math.max(0, all.indexOf(selected.trim().slice(0, 80)));
  const from = Math.max(0, at - EXCERPT_BEFORE);
  return all.slice(from, from + EXCERPT_CHARS);
}

/** The current selection, when it is quotable text of one message under `root`. */
export function readSelection(root: Element): Selected | null {
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) return null;
  const range = selection.getRangeAt(0);
  if (!root.contains(range.commonAncestorContainer)) return null;
  const message = messageOf(range);
  if (!message) return null;
  const text = markdownOf(range);
  if (!text) return null;
  return { text, excerpt: excerptOf(message, selection.toString()), rect: range.getBoundingClientRect() };
}
