import { useSyncExternalStore } from "react";

/**
 * Chats that finished, failed or stopped for approval while the user was not looking.
 * Kept in `localStorage`, so the mark survives a reload until the chat is opened.
 */
const STORAGE_KEY = "oort.unread";

function load(): Set<string> {
  try {
    return new Set(JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "[]") as string[]);
  } catch {
    // Storage is blocked or holds something else.
    return new Set();
  }
}

// Replaced on every change, so subscribers see a new snapshot.
let unread = load();
const listeners = new Set<() => void>();

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

export function setUnread(id: string, value: boolean) {
  if (unread.has(id) === value) return;
  unread = new Set(unread);
  if (value) unread.add(id);
  else unread.delete(id);
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify([...unread]));
  } catch {
    // Over quota or blocked: the mark still lives in memory.
  }
  listeners.forEach((l) => l());
}

export const useUnread = () => useSyncExternalStore(subscribe, () => unread);
