import type { Message } from "./en";

/*
 * Subagent timeline & trace (Stitch: Chat — Subagent Timeline & Trace (Redesign)).
 * The design keeps the timeline/trace labels in English in every locale; the runtime footer
 * reuses the existing `debug.*` keys (状態, ターン / LLM呼出, …).
 */
export const subagentTimelineEn = {
  "subagentTl.count": { one: "{{count}} subagent", other: "{{count}} subagents" },
  "subagentTl.done": "Done",
  "subagentTl.running": "Running",
  "subagentTl.waiting": "Waiting",
  "subagentTl.error": "Error",
  "subagentTl.trace": "Trace ↗",
  "subagentTl.tracing": "Tracing",
  "subagentTl.task": "Task",
  "subagentTl.result": "Result",
  "subagentTl.toggle": "Show or hide subagents",
  "traceV2.title": "Subagent trace",
  "traceV2.readOnly": "Read-only",
  "traceV2.depth": "Depth {{depth}}",
  "traceV2.cache": "Cache {{cache}}",
  "traceV2.toggleState": "Show or hide runtime state",
} as const satisfies Record<string, Message>;

export type SubagentTimelineKey = keyof typeof subagentTimelineEn;

export const subagentTimelineJa: Record<SubagentTimelineKey, Message> = { ...subagentTimelineEn };

export const subagentTimelineKo: Record<SubagentTimelineKey, Message> = { ...subagentTimelineEn };
