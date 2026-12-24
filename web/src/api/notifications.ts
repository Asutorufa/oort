/** Web Notification Center and IM channels (#98). */

import { request } from "./client";

const seg = encodeURIComponent;

export type NotificationEvent = "turn_completed" | "needs_approval" | "elicitation_required" | "session_halted" | "scheduled_run_completed" | "proactive_message" | "test";
export type Severity = "info" | "ok" | "warn" | "danger";
export type NotificationFilter = "all" | "unread" | "approval";

export interface NotificationItem {
  id: string;
  session_id: string | null;
  event_type: NotificationEvent;
  severity: Severity;
  title: string;
  body: string;
  payload: { call_id?: string; tool?: string; summary?: string; session_title?: string; [k: string]: unknown } | null;
  is_read: boolean;
  /** When an approval request or a question was answered (Unix ms). */
  resolved_at: number | null;
  created_at: number;
}

export interface NotificationCounts {
  all: number;
  unread: number;
  approval: number;
}

/** One message of `GET /api/notifications/events`. */
export type CenterEvent =
  | { kind: "created"; notification: NotificationItem; counts: NotificationCounts }
  | { kind: "updated"; notifications: NotificationItem[]; counts: NotificationCounts }
  | { kind: "removed"; ids: string[]; counts: NotificationCounts }
  | { kind: "reset"; counts: NotificationCounts };

export const EVENTS = ["turn_completed", "needs_approval", "elicitation_required", "session_halted", "scheduled_run_completed", "proactive_message"] as const;

export interface Rules {
  events: string[];
  min_turn_duration_secs: number;
  quiet_hours: string | null;
  /** Nothing about a session someone has open in a foreground tab. */
  only_when_unattended: boolean;
  /**
   * Whose sessions it hears about: `bound` only sessions bound to this channel or talking to
   * the bot it fronts, `all` every session, `auto` (absent: the default) `bound` for a two-way
   * chat and `all` for a one-way sink.
   */
  scope?: NotifyScope;
}

export type NotifyScope = "auto" | "bound" | "all";

/** The process of a plugin channel (`[[channels]]`, duplex NDJSON). */
export interface ChannelRuntime {
  plugin_id: string;
  plugin_name: string;
  state: "starting" | "healthy" | "backing_off" | "stopped" | "error";
  /** `healthy`, `backing_off: … (retry in 4s)`, or why it cannot start. */
  detail: string;
  last_stderr: string;
}

export type GroupPolicy = "mention_only" | "open" | "direct_only";
export type DefaultApproval = "ask_remote" | "always_ask" | "web_only";
/** How replies reach bound chats while a turn runs (#219). */
export type StreamMode = "auto" | "edit" | "off";
/** Something a channel does wherever it can (#282). */
export type AutoSwitch = "auto" | "off";
/** `voice`: only to voice messages. */
export type VoiceReplies = "off" | "voice" | "always";

export interface ChatPolicy {
  allowed_senders: string[];
  group_policy: GroupPolicy;
  default_approval: DefaultApproval;
  default_preset_id?: string;
  default_project_id?: string;
  default_provider_id?: string;
  default_model?: string;
  /** An external agent (ACP or Codex app-server) for `/new`, instead of a provider. */
  default_agent_id?: string;
  stream_mode?: StreamMode;
  /** Least time between two updates of a streamed reply (300-60000; default 1000). */
  stream_interval_ms?: number;
  /** Emoji on received messages: seen, done or failed. */
  ack_reactions?: AutoSwitch;
  /** Transcribing received voice messages. */
  voice_input?: AutoSwitch;
  voice_replies?: VoiceReplies;
}

export type ChannelMode = "notify_only" | "bidirectional";

export interface Channel {
  id: string;
  name: string;
  kind: string;
  mode: ChannelMode;
  enabled: boolean;
  /** Secrets come back as `••••••••`; sent back unchanged they keep the stored value. */
  config: Record<string, unknown>;
  rules: Rules;
  chat_policy: ChatPolicy;
  /** `healthy`, `stopped`, `starting`, `backing_off: …`, or why it cannot deliver. */
  health: string;
  runtime?: ChannelRuntime;
  binding_count: number;
  /** Where its platform sends requests, for kinds with the `webhook` capability. */
  webhook_url?: string;
  created_at: number;
  updated_at: number;
}

export interface ChannelKind {
  kind: string;
  name: string;
  /** `builtin` or `plugin:<id>`. */
  source: string;
  capabilities: {
    send: boolean;
    edit: boolean;
    inbound: boolean;
    stickers: boolean;
    stream?: boolean;
    // Absent when the kind does not have them (#282).
    attachments?: boolean;
    typing?: boolean;
    delete?: boolean;
    voice?: boolean;
    reactions?: boolean;
    webhook?: boolean;
    commands?: boolean;
  };
  modes: ChannelMode[];
  config_schema: Record<string, unknown>;
  available: boolean;
}

export interface ChannelBinding {
  id: string;
  channel_id: string;
  external_chat_id: string;
  external_thread_id: string;
  session_id: string;
  last_message_id: string | null;
  /** `null`: not known until the chat's next message. */
  is_direct: boolean | null;
  last_inbound_at: number | null;
  created_at: number;
  updated_at: number;
}

export interface ChannelPatch {
  name?: string;
  kind?: string;
  mode?: ChannelMode;
  enabled?: boolean;
  config?: Record<string, unknown>;
  rules?: Rules;
  chat_policy?: ChatPolicy;
}

export const WEB_CHANNEL = "web";

export const notifications = {
  list: (filter: NotificationFilter, before?: number) =>
    request<{ items: NotificationItem[]; counts: NotificationCounts }>(
      "GET",
      `/notifications?filter=${filter}&limit=50${before ? `&before=${before}` : ""}`,
    ),
  /** With the tab's id, so that its focus ends with the stream. */
  eventsUrl: (clientId: string) => `/api/notifications/events?client_id=${seg(clientId)}`,
  /** The session this tab shows in the foreground (`null` or hidden: none). */
  focus: (clientId: string, sessionId: string | null, visible: boolean, keepalive = false) =>
    fetch("/api/notifications/focus", {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ client_id: clientId, session_id: sessionId, visible }),
      keepalive,
    }).then(() => undefined),
  read: (id: string) => request<NotificationItem>("POST", `/notifications/${seg(id)}/read`),
  readAll: () => request<NotificationCounts>("POST", "/notifications/read-all"),
  clearRead: () => request<{ removed: string[] }>("DELETE", "/notifications?read_only=true"),
  approve: (id: string) => request<void>("POST", `/notifications/${seg(id)}/approve`),
  deny: (id: string) => request<void>("POST", `/notifications/${seg(id)}/deny`),
};

export const channels = {
  kinds: () => request<ChannelKind[]>("GET", "/channels/kinds"),
  list: () => request<Channel[]>("GET", "/channels"),
  get: (id: string) => request<Channel>("GET", `/channels/${seg(id)}`),
  create: (body: ChannelPatch) => request<Channel>("POST", "/channels", body),
  patch: (id: string, body: ChannelPatch) => request<Channel>("PATCH", `/channels/${seg(id)}`, body),
  remove: (id: string) => request<void>("DELETE", `/channels/${seg(id)}`),
  test: (id: string) => request<{ ok: boolean; error?: string }>("POST", `/channels/${seg(id)}/test`),
  bindings: (id: string) => request<ChannelBinding[]>("GET", `/channels/${seg(id)}/bindings`),
  unbind: (id: string, binding: string) => request<void>("DELETE", `/channels/${seg(id)}/bindings/${seg(binding)}`),
};
