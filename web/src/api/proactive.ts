/** Bots that write to a chat first (#293). */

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
}

/** Times are Unix milliseconds. */
export interface ProactiveChat {
  channel_id: string;
  chat_id: string;
  thread_id: string;
  channel: string;
  session_id: string;
  is_direct: boolean | null;
  muted: boolean;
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
  scratchpad: (bot: string, text: string) => request<Proactive>("PUT", `/bots/${seg(bot)}/proactive/scratchpad`, { text }),
  cancel: (bot: string, followup: string) => request<Proactive>("DELETE", `/bots/${seg(bot)}/proactive/followups/${seg(followup)}`),
  mute: (bot: string, c: ProactiveChat, muted: boolean) =>
    request<Proactive>("POST", `/bots/${seg(bot)}/proactive/mute`, { channel_id: c.channel_id, chat_id: c.chat_id, thread_id: c.thread_id, muted }),
};
