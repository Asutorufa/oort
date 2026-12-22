import { useSyncExternalStore } from "react";

/**
 * Private chats (#278). The server keeps them in memory only and marks them by their id. This
 * tab remembers which one it shows in `sessionStorage`, so a reload finds it again; the address
 * is always `#/private`, which keeps the id out of the browser's history.
 */
const STORAGE_KEY = "oort.privateChat";

/** The draft of a private chat that has not started yet. */
export const NEW_PRIVATE_DRAFT = "new-private";

export const isPrivateSession = (id: string | null | undefined): id is string => !!id?.startsWith("private_");
/** Whether what is typed under this draft key belongs to a private chat. */
export const isPrivateDraft = (key: string) => key === NEW_PRIVATE_DRAFT || isPrivateSession(key);

function load(): string | null {
  try {
    const id = sessionStorage.getItem(STORAGE_KEY);
    return isPrivateSession(id) ? id : null;
  } catch {
    return null;
  }
}

let active = load();
const listeners = new Set<() => void>();

function set(id: string | null) {
  if (id === active) return;
  active = id;
  try {
    if (id) sessionStorage.setItem(STORAGE_KEY, id);
    else sessionStorage.removeItem(STORAGE_KEY);
  } catch {
    // Storage is blocked: a reload starts a new private chat.
  }
  listeners.forEach((l) => l());
}

export const activePrivateChat = () => active;
export const openPrivateChat = (id: string) => set(id);

/** Forgets the chat if it is (still) the one shown; `false` when it was not. */
export function closePrivateChat(id: string): boolean {
  if (active !== id) return false;
  set(null);
  return true;
}

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

/** The private chat of this tab, if there is one. */
export const usePrivateChat = () => useSyncExternalStore(subscribe, activePrivateChat);
