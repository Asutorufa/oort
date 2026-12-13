import assert from "node:assert/strict";
import { test } from "node:test";
import { agoUnit, matches, parseDuration, showDuration } from "./notifyCenter.ts";

test("tabs take what belongs to them", () => {
  const approval = { is_read: false, event_type: "needs_approval" as const, resolved_at: null };
  assert.equal(matches(approval, "approval"), true);
  assert.equal(matches({ ...approval, resolved_at: 1 }, "approval"), false);
  assert.equal(matches({ ...approval, is_read: true }, "unread"), false);
  assert.equal(matches({ ...approval, event_type: "turn_completed" as const }, "all"), true);
});

test("durations read and print as the inputs show them", () => {
  assert.equal(parseDuration("15s"), 15);
  assert.equal(parseDuration(" 2m "), 120);
  assert.equal(parseDuration("1H"), 3600);
  assert.equal(parseDuration("90"), 90);
  assert.equal(parseDuration("soon"), null);
  assert.equal(showDuration(0), "0s");
  assert.equal(showDuration(15), "15s");
  assert.equal(showDuration(120), "2m");
  assert.equal(showDuration(7200), "2h");
});

test("relative times use the largest whole unit", () => {
  const now = 10 * 24 * 3600_000;
  assert.deepEqual(agoUnit(now - 30_000, now), { unit: "now", n: 0 });
  assert.deepEqual(agoUnit(now - 2 * 60_000, now), { unit: "m", n: 2 });
  assert.deepEqual(agoUnit(now - 3 * 3600_000, now), { unit: "h", n: 3 });
  assert.deepEqual(agoUnit(now - 2 * 24 * 3600_000, now), { unit: "d", n: 2 });
});
