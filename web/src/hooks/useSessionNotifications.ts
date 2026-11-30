import { useEffect, useRef } from "react";
import type { SessionSummary } from "../api/types";
import { useToast } from "../components/common/Toast";
import { useT, type Key } from "../i18n";
import { notifyPrefs, showNotification } from "../lib/desktopNotify";
import { diffSessions, type SessionEventKind, type SessionSnapshot } from "../lib/sessionEvents";
import { setUnread } from "../lib/unread";
import { navigate } from "./useHashRoute";

const LABEL: Record<SessionEventKind, Key> = {
  needs_approval: "notify.needsApproval",
  completed: "notify.completed",
  failed: "notify.failed",
};
const TONE = { needs_approval: "warn", completed: "ok", failed: "error" } as const;
const TOAST_MS = 8000;

/**
 * Tells the user when a chat they aren't looking at finishes, fails or waits for them: any chat
 * other than `viewed`, and `viewed` itself while the tab is hidden. Such chats stay marked unread
 * until they are looked at.
 */
export function useSessionNotifications(items: SessionSummary[] | null, viewed: string | null) {
  const toast = useToast();
  const t = useT();
  const seen = useRef<Map<string, SessionSnapshot> | null>(null);
  // Read when the list changes; switching chats or languages alone must not re-run the effect.
  const latest = useRef({ viewed, toast, t });
  latest.current = { viewed, toast, t };

  useEffect(() => {
    if (!items) return;
    const { next, events } = diffSessions(seen.current, items);
    seen.current = next;
    const { viewed, toast, t } = latest.current;
    for (const { kind, session } of events) {
      if (session.id === viewed && !document.hidden) continue;
      setUnread(session.id, true);
      const title = session.title || t("common.untitled");
      const label = t(LABEL[kind]);
      const open = () => navigate("chat", session.id);
      toast(title, TONE[kind], { detail: label, onClick: open, duration: TOAST_MS });
      const prefs = notifyPrefs();
      if (prefs.enabled && (document.hidden || prefs.scope === "background")) {
        showNotification(title, label, `oort-session-${session.id}`, open);
      }
    }
  }, [items]);

  // Looking at a chat reads it: on switching to it, or on coming back to the tab.
  useEffect(() => {
    if (!viewed) return;
    const read = () => {
      if (!document.hidden) setUnread(viewed, false);
    };
    read();
    document.addEventListener("visibilitychange", read);
    return () => document.removeEventListener("visibilitychange", read);
  }, [viewed]);
}
