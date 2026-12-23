/** Schedules (#53) and event triggers (#205). */

import { request } from "./client";
import type { ToolPolicy, WriteBack } from "./types";

export interface Schedule {
  id: string;
  name: string;
  enabled: boolean;
  cron_expr: string;
  timezone: string;
  prompt: string;
  preset_id?: string | null;
  provider_id?: string | null;
  model?: string | null;
  /** An external agent (ACP or Codex app-server) that runs the sessions instead of a preset and model. */
  driver?: string | null;
  project_id?: string | null;
  /** Schedules made before projects: a folder of its own. */
  workspace_root?: string | null;
  session_mode: "new_session" | "reuse_session";
  target_session_id?: string | null;
  tool_policy: ToolPolicy;
  max_turns: number;
  max_budget_usd?: number | null;
  /** When a finished run notifies (#258); absent on older servers: `always`. */
  notify_policy?: NotifyPolicy;
  next_run_at?: string | null;
  last_status?: string | null;
  /** The next 3 runs. */
  next_runs: string[];
  /** Short name of the time zone, e.g. `JST`. */
  zone: string;
  running: boolean;
}

export type NotifyPolicy = "always" | "only_on_change" | "silent";

/** A routine drafted from a conversation (#258): what the new-schedule dialog starts from. */
export interface ScheduleDraft {
  name: string;
  prompt: string;
  cron_expr: string;
  notify_policy: NotifyPolicy;
  session_mode: "new_session" | "reuse_session";
  preset_id?: string | null;
  provider_id?: string | null;
  model?: string | null;
  project_id?: string | null;
  workspace_root?: string | null;
}

export type ScheduleInput = Partial<Omit<Schedule, "id" | "next_runs" | "zone" | "running" | "next_run_at" | "last_status">>;

export interface ScheduleRun {
  id: string;
  session_id?: string | null;
  status: "running" | "ok" | "error" | "cancelled" | "skipped";
  started_at: string;
  finished_at?: string | null;
  cost_usd?: number | null;
  error_message?: string | null;
}

const at = (base: string, id: string) => `/${base}/${encodeURIComponent(id)}`;

export const schedules = {
  list: () => request<Schedule[]>("GET", "/schedules"),
  create: (input: ScheduleInput) => request<Schedule>("POST", "/schedules", input),
  update: (id: string, patch: ScheduleInput) => request<Schedule>("PATCH", at("schedules", id), patch),
  remove: (id: string) => request<void>("DELETE", at("schedules", id)),
  run: (id: string) => request<ScheduleRun>("POST", `${at("schedules", id)}/run`),
  runs: (id: string) => request<ScheduleRun[]>("GET", `${at("schedules", id)}/runs`),
  /** A routine drafted from a session's conversation; nothing is saved. */
  draftFromSession: (sessionId: string) => request<ScheduleDraft>("POST", `/sessions/${encodeURIComponent(sessionId)}/draft-schedule`),
};

export interface Trigger {
  /** Also the last part of the endpoint. */
  id: string;
  name: string;
  enabled: boolean;
  source: "generic" | "plugin";
  plugin_id?: string | null;
  kind: "webhook" | "poll";
  auth_kind: "bearer" | "hmac-sha256" | "plugin";
  auth_header?: string | null;
  auth_prefix?: string | null;
  /** `env:NAME`, or the masked secret. */
  secret_ref?: string | null;
  filter_expr?: string | null;
  entity_key_expr?: string | null;
  dedup_key_expr?: string | null;
  prompt_template: string;
  query?: string | null;
  interval_secs?: number | null;
  project_id?: string | null;
  /** `auto`: a classifier picks the project (or none) of each event before its session starts. */
  project_routing: "fixed" | "auto";
  /** The projects `auto` may choose from; empty or null: all. */
  routing_project_ids?: string[] | null;
  routing_instructions?: string | null;
  session_mode: "worktree" | "new_session";
  reuse_session_for_entity: boolean;
  preset_id?: string | null;
  driver?: string | null;
  /** Instead of the preset's or the project's model. */
  provider_id?: string | null;
  /** None: the provider's default. */
  model?: string | null;
  tool_policy: ToolPolicy;
  max_turns: number;
  max_budget_usd?: number | null;
  max_concurrent: number;
  cooldown_secs: number;
  /** False: events are stored in a chat without calling the LLM (#280). */
  auto_run: boolean;
  last_polled_at?: string | null;
  last_error?: string | null;
  endpoint_url: string;
  /** `--public-url` is set. */
  public: boolean;
  effective_header: string;
  secret_ready: boolean;
  /** False while its plugin is off or waits for a review. */
  available: boolean;
  plugin_name?: string | null;
  command?: string | null;
  events: string[];
  write_back: boolean;
}

export type TriggerInput = Partial<
  Pick<
    Trigger,
    | "id" | "name" | "enabled" | "auth_kind" | "auth_header" | "auth_prefix" | "secret_ref" | "filter_expr" | "entity_key_expr" | "dedup_key_expr"
    | "prompt_template" | "query" | "interval_secs" | "project_id" | "project_routing" | "routing_project_ids" | "routing_instructions" | "session_mode" | "reuse_session_for_entity" | "preset_id" | "driver" | "provider_id" | "model" | "tool_policy"
    | "max_turns" | "max_budget_usd" | "max_concurrent" | "cooldown_secs" | "auto_run"
  >
>;

export interface TriggerDelivery {
  id: string;
  entity_key?: string | null;
  status: "queued" | "dispatched" | "deduplicated" | "ignored" | "throttled" | "error";
  session_id?: string | null;
  summary?: string | null;
  error_message?: string | null;
  /** `created`: only stored, the trigger's `auto_run` is off. */
  run_status?: "ok" | "error" | "cancelled" | "created" | null;
  write_back?: WriteBack | null;
  /** The project an `auto` trigger chose (null with a reason: unassigned). */
  routed_project_id?: string | null;
  routing_reason?: string | null;
  received_at: string;
  finished_at?: string | null;
}

export interface TriggerTest {
  action: "dispatch" | "ignore" | "polled";
  events?: number;
  entity_key?: string;
  prompt?: string;
}

export const triggers = {
  list: () => request<Trigger[]>("GET", "/triggers"),
  create: (input: TriggerInput) => request<Trigger>("POST", "/triggers", input),
  update: (id: string, patch: TriggerInput) => request<Trigger>("PATCH", at("triggers", id), patch),
  remove: (id: string) => request<void>("DELETE", at("triggers", id)),
  /** Polls now; for webhooks, says what `payload` would do without starting a session. */
  test: (id: string, payload?: unknown) => request<TriggerTest>("POST", `${at("triggers", id)}/test`, { payload }),
  deliveries: (id: string) => request<TriggerDelivery[]>("GET", `${at("triggers", id)}/deliveries`),
};

/** The session was opened: its unread dot goes. */
export const markSessionRead = (id: string) => request<void>("POST", `${at("sessions", id)}/read`);
