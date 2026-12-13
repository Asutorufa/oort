/**
 * The session on screen (#98): opening it, coming back to the tab or to the window reads its
 * notifications and its unattended run, and the server hears what this tab is watching so that
 * it does not notify about it.
 */
import { useEffect, useRef } from "react";
import { markSessionRead } from "../../api/automation";
import { notifications as api } from "../../api/notifications";
import { SessionAttention } from "../../lib/sessionAttention";
import { CLIENT_ID, hasUnreadFor, onUnread } from "./store";

/** The server forgets a tab's focus after 75 s without news. */
const HEARTBEAT_MS = 30_000;

/** Sessions whose unattended run is unread, as their chats said. */
const runUnread = new Set<string>();
const readListeners = new Set<(sessionId: string) => void>();

const attention = new SessionAttention(
  {
    hasUnread: (id) => runUnread.has(id) || hasUnreadFor(id),
    markRead: (id) =>
      markSessionRead(id).then(() => {
        runUnread.delete(id);
        readListeners.forEach((l) => l(id));
      }),
    report: (session, visible) => void api.focus(CLIENT_ID, session, visible).catch(() => {}),
  },
  typeof document === "undefined" || !document.hidden,
);

/** Follows the tab's visibility and focus (mounted once, in `App`). */
export function useAttentionTracking() {
  useEffect(() => {
    const visibility = () => attention.setVisible(!document.hidden);
    const focus = () => attention.focused();
    const leave = () => void api.focus(CLIENT_ID, null, false, true).catch(() => {});
    document.addEventListener("visibilitychange", visibility);
    window.addEventListener("focus", focus);
    window.addEventListener("pagehide", leave);
    const beat = window.setInterval(() => attention.heartbeat(), HEARTBEAT_MS);
    const off = onUnread(() => attention.poke());
    return () => {
      document.removeEventListener("visibilitychange", visibility);
      window.removeEventListener("focus", focus);
      window.removeEventListener("pagehide", leave);
      window.clearInterval(beat);
      off();
      attention.dispose();
    };
  }, []);
}

/** The chat shows `sessionId` (`null`: none, or not visible); `onRead` runs once it was read. */
export function useSessionAttention(sessionId: string | null, runIsUnread: boolean, onRead: () => void) {
  const onReadRef = useRef(onRead);
  useEffect(() => {
    onReadRef.current = onRead;
  });
  useEffect(() => {
    const l = (id: string) => id === sessionId && onReadRef.current();
    readListeners.add(l);
    return () => void readListeners.delete(l);
  }, [sessionId]);
  useEffect(() => {
    if (sessionId && runIsUnread) {
      runUnread.add(sessionId);
      attention.poke();
    }
  }, [sessionId, runIsUnread]);
  useEffect(() => {
    attention.setSession(sessionId);
    return () => attention.setSession(null);
  }, [sessionId]);
}
