import assert from "node:assert/strict";
import { test } from "node:test";
import type { AgentEvent } from "../api/types";
import { clipFor, dwellLeft, DWELL_MS, moodOf, NO_RUN, trackRun } from "./botStage.ts";

const started = { event: "turn_started", turn: 1 } as AgentEvent;
const interrupted = { event: "interrupted", during: "llm_stream" } as AgentEvent;
const completed = { event: "completed" } as AgentEvent;
const after = (...events: Parameters<typeof trackRun>[1][]) => events.reduce(trackRun, NO_RUN).completed;

test("only a run that ended well counts as done", () => {
  assert.equal(after(started, started, completed), 1);
  assert.equal(after(started, completed, { event: "loop_exited" }, started, completed), 2);
  // Stopped: an external agent completes after it.
  assert.equal(after(started, interrupted, completed), 0);
  assert.equal(after(started, { event: "loop_exited" }), 0);
  assert.equal(after(started, { event: "halted", reason: "x" } as AgentEvent, completed), 0);
  // It asks the user something.
  assert.equal(after(started, { event: "phase_changed", phase: "awaiting_approval" } as AgentEvent, completed), 0);
  // Interrupted by a message, then answered.
  assert.equal(after(started, interrupted, started, completed), 1);
  // Nothing ran, such as a compaction by hand.
  assert.equal(after(completed), 0);
});

test("other events leave the run as it is", () => {
  const run = trackRun(NO_RUN, started);
  assert.equal(trackRun(run, { event: "text_delta", block_id: "1:0", delta: "a" } as AgentEvent), run);
});

test("waiting for the user comes before working, and working before thinking", () => {
  const all = { failed: false, waiting: true, working: true, busy: true };
  assert.equal(moodOf(all), "waiting");
  assert.equal(moodOf({ ...all, waiting: false }), "working");
  assert.equal(moodOf({ ...all, waiting: false, working: false }), "thinking");
  assert.equal(moodOf({ failed: false, waiting: false, working: false, busy: false }), "idle");
  assert.equal(moodOf({ ...all, failed: true }), "idle");
  assert.equal(clipFor("waiting"), "idle");
});

test("only thinking and working wait for each other", () => {
  assert.equal(dwellLeft("thinking", "working", 1000, 1100), DWELL_MS - 100);
  assert.equal(dwellLeft("working", "thinking", 1000, 1000 + DWELL_MS), 0);
  assert.equal(dwellLeft("working", "waiting", 1000, 1001), 0);
  assert.equal(dwellLeft("thinking", "done", 1000, 1001), 0);
});
