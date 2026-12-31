import assert from "node:assert/strict";
import { test } from "node:test";
import { adoptCompaction, endCompaction, MAX_COMPACTION_TEXT, pushCompactionDelta, startCompaction } from "./compaction.ts";

test("deltas move the phase on and are kept per kind", () => {
  let c = startCompaction(1000);
  assert.deepEqual([c.phase, c.lastDeltaAt], ["waiting", null]);
  c = pushCompactionDelta(c, "thinking", "hmm", 1500)!;
  assert.equal(c.phase, "thinking");
  c = pushCompactionDelta(c, "text", "goal 🎯", 1700)!;
  assert.equal(c.thinkingChars, 3);
  assert.deepEqual([c.phase, c.thinking, c.text, c.totalChars, c.lastDeltaAt, c.truncated], ["writing", "hmm", "goal 🎯", 9, 1700, false]);
});

test("a runaway stream keeps only its end", () => {
  const c = pushCompactionDelta(startCompaction(0), "text", "🎯".repeat(MAX_COMPACTION_TEXT) + "x", 1)!;
  assert.ok(c.truncated && c.text.length <= MAX_COMPACTION_TEXT);
  assert.ok(c.text.startsWith("🎯") && c.text.endsWith("🎯x"));
  assert.equal(c.totalChars, MAX_COMPACTION_TEXT + 1);
});

test("the end is recorded once, and late output is dropped", () => {
  const done = endCompaction(pushCompactionDelta(startCompaction(0), "text", "a", 1), "done", 5);
  // `completed` follows `compacted`.
  assert.equal(endCompaction(done, "stopped", 9), done);
  assert.equal(pushCompactionDelta(done, "text", "b", 9), done);
  assert.deepEqual([done?.outcome, done?.endedAt, done?.text], ["done", 5, "a"]);
  assert.equal(endCompaction(null, "done", 1), null);
});

test("a fresh connection adopts the server's view", () => {
  const wire = { elapsed_ms: 4000, last_delta_age_ms: 300, thinking: "hmm", text: "", total_chars: 90_000, thinking_chars: 90_000, truncated: true };
  const c = adoptCompaction(null, wire, 10_000)!;
  assert.deepEqual([c.startedAt, c.lastDeltaAt, c.phase, c.totalChars, c.thinkingChars, c.truncated, c.outcome], [6000, 9700, "thinking", 90_000, 90_000, true, null]);
  assert.equal(adoptCompaction(c, undefined, 11_000)?.outcome, "ended");
  assert.equal(adoptCompaction(null, undefined, 1), null);
});
