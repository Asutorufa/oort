import { useSyncExternalStore } from "react";

/** `hidden`: only while the tab is hidden. `background`: also for chats that aren't open. */
export type NotifyScope = "hidden" | "background";
export interface NotifyPrefs {
  enabled: boolean;
  scope: NotifyScope;
}

const KEY = "oort.notify";
const DEFAULTS: NotifyPrefs = { enabled: false, scope: "hidden" };

function load(): NotifyPrefs {
  try {
    return { ...DEFAULTS, ...(JSON.parse(localStorage.getItem(KEY) ?? "{}") as Partial<NotifyPrefs>) };
  } catch {
    return DEFAULTS;
  }
}

let prefs = load();
const listeners = new Set<() => void>();
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

export const notifyPrefs = () => prefs;
export function setNotifyPrefs(change: Partial<NotifyPrefs>) {
  prefs = { ...prefs, ...change };
  try {
    localStorage.setItem(KEY, JSON.stringify(prefs));
  } catch {
    // Blocked storage: the choice lasts until the page closes.
  }
  listeners.forEach((l) => l());
}
export const useNotifyPrefs = () => useSyncExternalStore(subscribe, notifyPrefs);

/** `unsupported` includes pages served over plain HTTP, where browsers refuse notifications. */
export function notifyPermission(): NotificationPermission | "unsupported" {
  return "Notification" in window && window.isSecureContext ? Notification.permission : "unsupported";
}

export function showNotification(title: string, body: string, tag: string, onClick: () => void) {
  if (notifyPermission() !== "granted") return;
  try {
    // The tag makes several tabs (or a repeat) replace one notification instead of stacking.
    const n = new Notification(title, { body, tag });
    n.onclick = () => {
      window.focus();
      onClick();
      n.close();
    };
  } catch {
    // Some mobile browsers only allow notifications from a service worker.
  }
}
