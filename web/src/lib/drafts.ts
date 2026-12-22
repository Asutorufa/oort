import { useCallback, useSyncExternalStore } from "react";
import type { CommandInfo } from "../api/types";
import type { Quote } from "./quote";
import { isPrivateDraft } from "./privateChat";

/**
 * Unsent composer input, per conversation (and `"new"` for the new-chat screen).
 *
 * The composer reads and writes this store instead of holding the state itself, so switching
 * chats loses nothing and a send that finishes after the switch still clears what it sent.
 * `sessionStorage` carries it over a reload of the same tab. Attached files are not kept, and
 * drafts of private chats (#278) only live in memory.
 */
export interface Draft {
  text: string;
  quotes: Quote[];
  /** Skills attached as chips. */
  chips: CommandInfo[];
  /** Workspace files picked with `@`. */
  mentions: string[];
}

export const NEW_DRAFT = "new";
const STORAGE_KEY = "oort.drafts";
const EMPTY: Draft = { text: "", quotes: [], chips: [], mentions: [] };

const isEmpty = (d: Draft) => !d.text.trim() && !d.quotes.length && !d.chips.length && !d.mentions.length;
/** Whitespace alone is kept while typing, but is not a draft worth storing. */
const isBlank = (d: Draft) => !d.text && !d.quotes.length && !d.chips.length && !d.mentions.length;

function load(): Map<string, Draft> {
  try {
    const saved = JSON.parse(sessionStorage.getItem(STORAGE_KEY) ?? "{}") as Record<string, Partial<Draft>>;
    return new Map(Object.entries(saved).map(([key, d]) => [key, { ...EMPTY, ...d }]));
  } catch {
    // Storage is blocked or holds something else.
    return new Map();
  }
}

const drafts = load();
const listeners = new Set<() => void>();

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

export const getDraft = (key: string) => drafts.get(key) ?? EMPTY;

function put(key: string, draft: Draft) {
  if (isBlank(draft)) {
    if (!drafts.delete(key)) return;
  } else drafts.set(key, draft);
  try {
    sessionStorage.setItem(STORAGE_KEY, JSON.stringify(Object.fromEntries([...drafts].filter(([k]) => !isPrivateDraft(k)))));
  } catch {
    // Over quota or blocked: the draft still lives in memory.
  }
  listeners.forEach((l) => l());
}

export function updateDraft(key: string, change: (draft: Draft) => Partial<Draft>) {
  const draft = getDraft(key);
  put(key, { ...draft, ...change(draft) });
}

export const deleteDraft = (key: string) => put(key, EMPTY);

/** Takes what was just sent out of the draft; anything added meanwhile stays. */
export function settleDraft(key: string, sent: { text?: string; quoteIds?: number[]; chips?: string[]; mentions?: string[] }) {
  updateDraft(key, (d) => ({
    text: d.text === sent.text ? "" : d.text,
    quotes: d.quotes.filter((q) => !sent.quoteIds?.includes(q.id)),
    chips: d.chips.filter((c) => !sent.chips?.includes(c.name)),
    mentions: d.mentions.filter((m) => !sent.mentions?.includes(m)),
  }));
}

export function useDraft(key: string): Draft {
  return useSyncExternalStore(
    subscribe,
    useCallback(() => getDraft(key), [key]),
  );
}

/** A string, so that subscribers re-render only when the set changes, not on every keystroke. */
const draftKeys = () => [...drafts].flatMap(([key, d]) => (isEmpty(d) ? [] : [key])).join("\n");

/** Which conversations hold unsent input. */
export function useDraftKeys(): Set<string> {
  return new Set(useSyncExternalStore(subscribe, draftKeys).split("\n"));
}
