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
