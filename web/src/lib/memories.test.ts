import assert from "node:assert/strict";
import test from "node:test";
import { isMemorySave, parseRemembered, visibilityFor } from "./memories.ts";

test("picked bots become global, bot_only or selected_bots", () => {
  const bots = ["mia", "leo"];
  assert.deepEqual(visibilityFor(true, ["mia"], bots), { scope_type: "global", allowed_bot_ids: [] });
  assert.deepEqual(visibilityFor(false, [], bots), { scope_type: "global", allowed_bot_ids: [] });
  assert.deepEqual(visibilityFor(false, ["mia", "mia", "gone"], bots), { scope_type: "bot_only", allowed_bot_ids: ["mia"] });
  assert.deepEqual(visibilityFor(false, ["leo", "mia"], bots), { scope_type: "selected_bots", allowed_bot_ids: ["leo", "mia"] });
});

test("memory_save results become a Remembered chip", () => {
  assert.deepEqual(parseRemembered('{"status":"saved","id":"m1","title":"Window seats","category":"preferences"}'), {
    status: "saved",
    id: "m1",
    title: "Window seats",
  });
  assert.equal(parseRemembered("Saved memory m1 (Window seats)."), null);
  assert.equal(parseRemembered('{"status":"saved"}'), null);
  assert.ok(isMemorySave("memory_save") && isMemorySave("mcp__oort__memory_save") && !isMemorySave("memory_search"));
});
