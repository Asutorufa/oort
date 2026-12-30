import { useEffect, useState } from "react";
import { isPrivateSession, openPrivateChat } from "../lib/privateChat";

export type View = "chat" | "private" | "mission" | "library" | "apps" | "bots" | "general" | "desktop" | "usage" | "notifications" | "projects" | "ssh" | "acp" | "worktrees" | "mcp" | "approvals" | "sandbox" | "skills" | "stickers" | "memories" | "models" | "presets" | "schedules" | "triggers" | "plugins";
/**
 * Views that replace the chat in the main area: Mission Control (#199), Library (#318),
 * Connect My Apps (#255) and the Bot roster (#256). Every other view but the chat is a page of the settings workspace.
 */
export type MainView = "mission" | "library" | "apps" | "bots";
export const MAIN_VIEWS: readonly View[] = ["mission", "library", "apps", "bots"];
export const isMainView = (v: View): v is MainView => MAIN_VIEWS.includes(v);
/** The conversation: an ordinary one, or this tab's private chat (#278), whose id is never in the address. */
export type ChatRoute = "chat" | "private";
export const isChatView = (v: View): v is ChatRoute => v === "chat" || v === "private";
export type SettingsView = Exclude<View, ChatRoute | MainView>;
export const VIEWS: View[] = ["chat", "private", "mission", "library", "apps", "bots", "general", "desktop", "usage", "notifications", "projects", "ssh", "acp", "worktrees", "mcp", "approvals", "sandbox", "skills", "stickers", "memories", "models", "presets", "schedules", "triggers", "plugins"];

export interface Route {
  view: View;
  /** Selected item of the view (session / server / skill / provider / preset id, or "new"). */
  id: string | null;
}

/** `#/chat/<id>`, `#/general`, `#/mcp`, …; older links (`#/s/<id>`, `#/sessions/<id>`, `#/providers`) still work. */
function parse(hash: string): Route {
  const legacy = hash.match(/^#\/(?:s|sessions)\/(.+)$/);
  if (legacy) return { view: "chat", id: legacy[1] };
  const [, rawView, id] = hash.match(/^#\/([^/]+)(?:\/(.+))?$/) ?? [];
  const view = rawView === "providers" ? "models" : rawView;
  if (view === "private" || (view === "chat" && isPrivateSession(id))) return { view: "private", id: null };
  return VIEWS.includes(view as View) ? { view: view as View, id: id ? decodeURIComponent(id) : null } : { view: "chat", id: null };
}

/** A private chat is always just `#/private`. */
export const href = (view: View, id?: string | null) =>
  view === "private" || (view === "chat" && isPrivateSession(id)) ? "#/private" : `#/${view}${id ? `/${encodeURIComponent(id)}` : ""}`;

export function navigate(view: View, id?: string | null) {
  if (view === "chat" && isPrivateSession(id)) openPrivateChat(id);
  window.location.hash = href(view, id).slice(1);
}

/** Like `navigate`, without a new history entry. */
export function replace(view: View, id?: string | null) {
  window.location.replace(href(view, id));
}

export function useHashRoute(): Route {
  const [route, setRoute] = useState(() => parse(window.location.hash));
  useEffect(() => {
    const onHash = () => setRoute(parse(window.location.hash));
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, []);
  return route;
}
