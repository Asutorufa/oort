/** What a bot's figure in a chat is doing (#328): the pure parts of its state machine. */
import type { AgentEvent } from "../api/types";
import type { Clip } from "./avatarPack";

/** `waiting`: for the user to approve or answer something. */
export type Mood = "idle" | "thinking" | "working" | "waiting" | "done";

/** Whether the run in progress may still end well, and how many did while the chat was open. */
export interface Run {
  open: boolean;
  completed: number;
}

export const NO_RUN: Run = { open: false, completed: 0 };

const close = (run: Run): Run => (run.open ? { ...run, open: false } : run);

/**
 * Follows a run by its events. `completed` alone does not say that it went well: an external agent
 * sends it after a stop too, and when it goes on to wait for the user.
 */
export function trackRun(run: Run, ev: AgentEvent | { event: "loop_exited" }): Run {
  switch (ev.event) {
    case "turn_started":
      return run.open ? run : { ...run, open: true };
    case "completed":
      return run.open ? { open: false, completed: run.completed + 1 } : run;
    case "phase_changed":
      return ev.phase === "awaiting_approval" ? close(run) : run;
    case "interrupted":
    case "halted":
    case "loop_exited":
      return close(run);
    default:
      return run;
  }
}

/** Waiting for the user comes first, then tools and subagents, then thinking. A failure rests. */
export function moodOf(s: { failed: boolean; waiting: boolean; working: boolean; busy: boolean }): Mood {
  if (s.failed) return "idle";
  if (s.waiting) return "waiting";
  if (s.working) return "working";
  return s.busy ? "thinking" : "idle";
}

/** The clip of a mood: nobody looks busy, or pleased, while the user is asked something. */
export const clipFor = (mood: Mood): Clip => (mood === "waiting" ? "idle" : mood);

/** How long `done` shows before the figure rests. */
export const DONE_MS = 4000;
/** The least time between thinking and working, so that quick tools do not make it flicker. */
export const DWELL_MS = 400;

/** How long the change from `shown` (since `since`) to `next` still has to wait. */
export function dwellLeft(shown: Mood, next: Mood, since: number, now: number): number {
  const quick = (m: Mood) => m === "thinking" || m === "working";
  return shown !== next && quick(shown) && quick(next) ? Math.max(0, since + DWELL_MS - now) : 0;
}
