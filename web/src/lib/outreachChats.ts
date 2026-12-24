/** The chats of a bot that may write first (#293), as the bot editor lists them. */
import type { ChatKey, ProactiveChat, ProactiveSettings } from "../api/proactive";

/** Web chats listed before "Show all": a bot can have hundreds. */
export const WEB_SHOWN = 6;

export const chatId = (c: ChatKey) => `${c.channel_id} ${c.chat_id} ${c.thread_id}`;

/** The chat chosen for the looks, whether it can be written to now or not. */
export function pinnedChat(s: Pick<ProactiveSettings, "heartbeat_channel_id" | "heartbeat_chat_id" | "heartbeat_thread_id">): ChatKey | null {
  if (s.heartbeat_channel_id === null || s.heartbeat_chat_id === null) return null;
  return { channel_id: s.heartbeat_channel_id, chat_id: s.heartbeat_chat_id, thread_id: s.heartbeat_thread_id ?? "" };
}

/** What a chat is called: a session's title, or the ids a messaging app gives. */
export const chatName = (c: Pick<ProactiveChat, "is_web" | "title" | "chat_id" | "thread_id">, untitled: string) =>
  c.is_web ? c.title.trim() || untitled : [c.chat_id, c.thread_id].filter(Boolean).join(" · ");

/** In the server's order, without the web chats past the first few that nothing was set for. */
export function shownChats<C extends ChatKey & Pick<ProactiveChat, "is_web" | "muted">>(chats: C[], pinned: ChatKey | null, all: boolean): C[] {
  let web = 0;
  return chats.filter((c) => !c.is_web || ++web <= WEB_SHOWN || all || c.muted || (pinned !== null && chatId(c) === chatId(pinned)));
}
