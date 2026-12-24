/** Bots that write to a chat first, in a messaging app or here in the web UI (#293). */

import { request } from "./client";

const seg = encodeURIComponent;

export interface ProactiveSettings {
  enabled: boolean;
  timezone: string;
  /** `HH:MM-HH:MM` in `timezone`. */
  quiet_hours: string | null;
  daily_limit: number;
  cooldown_secs: number;
  max_unanswered: number;
  daily_budget_usd: number | null;
  /** Looks a day at whether there is something to say, 0–3. */
  heartbeats_per_day: number;
  /** Goes over the day's conversations at night. */
  dreaming: boolean;
  /** The chat those looks go to while it is `open`; all `null`: the one last heard from. */
  heartbeat_channel_id: string | null;
  heartbeat_chat_id: string | null;
  heartbeat_thread_id: string | null;
}

/** The platform's ids; a chat of the web UI is `web` and its session. */
export interface ChatKey {
  channel_id: string;
  chat_id: string;
  thread_id: string;
}

/** Times are Unix milliseconds. */
export interface ProactiveChat extends ChatKey {
  channel: string;
  /** The session itself is the chat. */
  is_web: boolean;
  /** The session's. */
  title: string;
  session_id: string;
  is_direct: boolean | null;
  muted: boolean;
  /** The bot may write there: a direct chat, neither muted nor archived, its channel on. */
  open: boolean;
  unanswered: number;
  last_sent_at: number | null;
  last_user_at: number | null;
}

export interface ProactiveRun {
  id: string;
  kind: "follow_up" | "heartbeat" | "dreaming";
  session_id: string | null;
  status: "running" | "sent" | "silent" | "done" | "error" | "cancelled";
  detail: string | null;
  text: string | null;
  sent_at: number | null;
  cost_usd: number | null;
  started_at: number;
}

/** Something the bot means to come back to. */
export interface FollowUp {
  id: string;
  channel_id: string;
  chat_id: string;
  thread_id: string;
  intent: string;
  next_at: number;
  /** Why it was put off, if it was. */
  reason: string | null;
}

export interface Proactive {
  configured: boolean;
  settings: ProactiveSettings;
  sent_today: number;
  spent_today_usd: number;
  chats: ProactiveChat[];
  followups: FollowUp[];
  runs: ProactiveRun[];
  next_heartbeat_at: number | null;
  next_dream_at: number | null;
  scratchpad: string;
}

export const proactive = {
  get: (bot: string) => request<Proactive>("GET", `/bots/${seg(bot)}/proactive`),
  update: (bot: string, patch: Partial<ProactiveSettings>) => request<Proactive>("PUT", `/bots/${seg(bot)}/proactive`, patch),
  /** Sends the looks to a chat, or with `null` to the one last heard from. */
  pin: (bot: string, c: ChatKey | null) =>
    proactive.update(bot, { heartbeat_channel_id: c?.channel_id ?? null, heartbeat_chat_id: c?.chat_id ?? null, heartbeat_thread_id: c?.thread_id || null }),
  scratchpad: (bot: string, text: string) => request<Proactive>("PUT", `/bots/${seg(bot)}/proactive/scratchpad`, { text }),
  cancel: (bot: string, followup: string) => request<Proactive>("DELETE", `/bots/${seg(bot)}/proactive/followups/${seg(followup)}`),
  mute: (bot: string, c: ChatKey, muted: boolean) =>
    request<Proactive>("POST", `/bots/${seg(bot)}/proactive/mute`, { channel_id: c.channel_id, chat_id: c.chat_id, thread_id: c.thread_id, muted }),
};
