/**
 * The Web Notification Center's state (#98): one SSE connection for the whole app, the list of
 * the current tab, the counts, and where the popover is anchored.
 */
import { useEffect, useSyncExternalStore } from "react";
import { notifications as api, type CenterEvent, type NotificationCounts, type NotificationFilter, type NotificationItem } from "../../api/notifications";
import { notifyPrefs, showNotification } from "../../lib/desktopNotify";
import { navigate } from "../../hooks/useHashRoute";
import { matches } from "../../lib/notifyCenter";

export interface CenterState {
  items: NotificationItem[];
  counts: NotificationCounts;
  filter: NotificationFilter;
  /** The SSE stream is connected. */
  live: boolean;
  loaded: boolean;
  open: boolean;
  /** The sidebar entry (or the rail's bell) it opens from, beside the bottom left. */
  anchor: DOMRect | null;
}

let state: CenterState = {
  items: [],
  counts: { all: 0, unread: 0, approval: 0 },
  filter: "all",
  live: false,
  loaded: false,
  open: false,
  anchor: null,
};
const listeners = new Set<() => void>();
const set = (change: Partial<CenterState>) => {
  state = { ...state, ...change };
  listeners.forEach((l) => l());
};
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => void listeners.delete(l);
};

export const useCenter = () => useSyncExternalStore(subscribe, () => state);


let loading = 0;
async function load(filter = state.filter) {
  const ticket = ++loading;
  try {
    const r = await api.list(filter);
    if (ticket === loading) set({ items: r.items, counts: r.counts, loaded: true });
  } catch {
    // The stream's next `reset` tries again.
  }
}

export function setFilter(filter: NotificationFilter) {
  if (filter === state.filter) return;
  set({ filter });
  void load(filter);
}

export function openCenter(el: HTMLElement) {
  if (state.open) return closeCenter();
  // Measured from the sidebar's edge (not the button's), so the popover keeps its gap from the rail.
  const r = el.getBoundingClientRect();
  const edge = el.closest(".sidebar")?.getBoundingClientRect().right ?? r.right;
  set({ open: true, anchor: new DOMRect(r.left, r.top, Math.max(r.right, edge) - r.left, r.height) });
  void load();
}

export const closeCenter = () => set({ open: false });

/** Opens the session the notification is about, and marks it read. */
export function openNotification(n: NotificationItem) {
  if (!n.is_read) void api.read(n.id).catch(() => {});
  closeCenter();
  if (n.session_id) navigate("chat", n.session_id);
}

function apply(e: CenterEvent) {
  const { filter } = state;
  switch (e.kind) {
    case "reset":
      set({ counts: e.counts });
      void load();
      return;
    case "created": {
      const n = e.notification;
      set({ counts: e.counts, items: matches(n, filter) ? [n, ...state.items.filter((x) => x.id !== n.id)] : state.items });
      const prefs = notifyPrefs();
      if (prefs.enabled && (document.hidden || prefs.scope === "background")) {
        showNotification(n.title, n.body, `oort-notify-${n.id}`, () => openNotification(n));
      }
      return;
    }
    case "updated": {
      const by = new Map(e.notifications.map((n) => [n.id, n]));
      // What no longer belongs to the tab leaves it (read in Unread, answered in Approval).
      const items = state.items.flatMap((x) => {
        const n = by.get(x.id) ?? x;
        return matches(n, filter) ? [n] : [];
      });
      set({ counts: e.counts, items });
      return;
    }
    case "removed":
      set({ counts: e.counts, items: state.items.filter((x) => !e.ids.includes(x.id)) });
  }
}

/** Keeps the app's one stream open (mounted once, in `App`). */
export function useNotificationFeed() {
  useEffect(() => {
    const es = new EventSource(api.eventsUrl());
    es.onopen = () => set({ live: true });
    es.onerror = () => set({ live: false });
    es.onmessage = (m) => {
      try {
        apply(JSON.parse(m.data) as CenterEvent);
      } catch {
        // A message this version does not know.
      }
    };
    return () => {
      es.close();
      set({ live: false });
    };
  }, []);
}
