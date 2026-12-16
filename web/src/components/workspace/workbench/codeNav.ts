/** Pure helpers for lightweight go-to-definition and navigation history in `CodeEditor` (#240). */

export interface NavPoint {
  root: string;
  path: string;
  line: number;
  col: number;
}

export interface NavHistoryState {
  entries: NavPoint[];
  index: number;
}

const MAX_NAV_HISTORY = 50;

export const EMPTY_NAV_HISTORY: NavHistoryState = { entries: [], index: -1 };

function isWordChar(ch: string): boolean {
  return /[A-Za-z0-9_$]/.test(ch);
}

const NON_NAV_KEYWORDS = new Set([
  "if", "else", "for", "while", "loop", "match", "switch", "case",
  "return", "break", "continue", "const", "let", "var", "fn", "pub",
  "mod", "use", "struct", "enum", "trait", "impl", "type", "class",
  "interface", "function", "async", "await", "import", "export", "from",
  "default", "true", "false", "null", "undefined", "self", "Self",
  "this", "super", "crate", "new", "void",
]);

export interface NavTokenSpan {
  /** 0-based start character index in the line. */
  start: number;
  /** 0-based exclusive end character index in the line. */
  end: number;
  text: string;
}

/**
 * Finds a navigable identifier or quoted import path at 0-based `col0` in `lineText`.
 * Returns `null` on whitespace, punctuation, numbers, or language keywords.
 */
export function findNavTokenInLine(lineText: string, col0: number): NavTokenSpan | null {
  if (!lineText || col0 < 0 || col0 >= lineText.length) return null;

  // 1. Quoted import / include path on this line.
  const importRe = /(?:from\s+|require\(|import\(|#include\s+)\s*(['"])([^'"]+)\1/g;
  for (const m of lineText.matchAll(importRe)) {
    const fullIdx = m.index ?? -1;
    if (fullIdx < 0) continue;
    const pathText = m[2];
    const quoteIdx = lineText.indexOf(m[1], fullIdx);
    const start = quoteIdx + 1;
    const end = start + pathText.length;
    if (col0 >= start && col0 < end) {
      return { start, end, text: pathText };
    }
  }

  // 2. Identifier under cursor.
  if (!isWordChar(lineText[col0])) return null;
  let start = col0;
  while (start > 0 && isWordChar(lineText[start - 1])) start -= 1;
  let end = col0 + 1;
  while (end < lineText.length && isWordChar(lineText[end])) end += 1;
  const text = lineText.slice(start, end);
  if (text.length < 2 || /^\d/.test(text) || NON_NAV_KEYWORDS.has(text)) return null;
  return { start, end, text };
}

/** Extracts the identifier under or immediately adjacent to `offset`. */
export function extractWordAt(text: string, offset: number): string {
  if (!text) return "";
  const clamped = Math.max(0, Math.min(offset, text.length));
  let pos = clamped;
  if (pos === text.length || !isWordChar(text[pos])) {
    if (pos > 0 && isWordChar(text[pos - 1])) {
      pos -= 1;
    } else {
      return "";
    }
  }
  let start = pos;
  while (start > 0 && isWordChar(text[start - 1])) start -= 1;
  let end = pos + 1;
  while (end < text.length && isWordChar(text[end])) end += 1;
  return text.slice(start, end);
}

/** Returns the text of the 1-based line `line`. */
export function lineTextAt(text: string, line: number): string {
  if (line < 1) return "";
  const lines = text.split("\n");
  return lines[line - 1] ?? "";
}

/** Converts 1-based `(line, col)` into a 0-based string offset inside `text`. */
export function offsetForLineCol(text: string, line: number, col = 1): number {
  const targetLine = Math.max(1, line);
  const targetCol = Math.max(1, col);
  let curLine = 1;
  let idx = 0;
  while (curLine < targetLine && idx < text.length) {
    const nl = text.indexOf("\n", idx);
    if (nl === -1) return text.length;
    idx = nl + 1;
    curLine += 1;
  }
  const lineEnd = text.indexOf("\n", idx);
  const maxColOffset = (lineEnd === -1 ? text.length : lineEnd) - idx;
  return idx + Math.min(targetCol - 1, Math.max(0, maxColOffset));
}

function samePoint(a: NavPoint, b: NavPoint): boolean {
  return a.root === b.root && a.path === b.path && a.line === b.line;
}

/** Records a jump from `from` to `to`, discarding any forward branch. */
export function pushNavJump(state: NavHistoryState, from: NavPoint, to: NavPoint): NavHistoryState {
  const base = state.index >= 0 ? state.entries.slice(0, state.index + 1) : [];
  if (base.length === 0 || !samePoint(base[base.length - 1], from)) {
    base.push(from);
  }
  if (!samePoint(base[base.length - 1], to)) {
    base.push(to);
  }
  const trimmed = base.length > MAX_NAV_HISTORY ? base.slice(base.length - MAX_NAV_HISTORY) : base;
  return { entries: trimmed, index: trimmed.length - 1 };
}

export function stepNavBack(state: NavHistoryState): { state: NavHistoryState; target: NavPoint | null } {
  if (state.index <= 0) return { state, target: null };
  const nextIndex = state.index - 1;
  return {
    state: { entries: state.entries, index: nextIndex },
    target: state.entries[nextIndex],
  };
}

export function stepNavForward(state: NavHistoryState): { state: NavHistoryState; target: NavPoint | null } {
  if (state.index < 0 || state.index >= state.entries.length - 1) return { state, target: null };
  const nextIndex = state.index + 1;
  return {
    state: { entries: state.entries, index: nextIndex },
    target: state.entries[nextIndex],
  };
}

export interface EditorViewState {
  top: number;
  left: number;
  selStart: number;
  selEnd: number;
}

const MAX_VIEW_STATES = 100;
const tabViewStates = new Map<string, EditorViewState>();

export function getTabViewState(viewKey: string): EditorViewState | undefined {
  return tabViewStates.get(viewKey);
}

export function saveTabViewState(viewKey: string, state: EditorViewState): void {
  if (tabViewStates.size >= MAX_VIEW_STATES && !tabViewStates.has(viewKey)) {
    const oldest = tabViewStates.keys().next().value;
    if (oldest !== undefined) tabViewStates.delete(oldest);
  }
  tabViewStates.set(viewKey, state);
}

export function clearTabViewState(viewKey: string): void {
  tabViewStates.delete(viewKey);
}
