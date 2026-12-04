import assert from "node:assert/strict";
import { test } from "node:test";
import { moveId, orderTabs } from "./tabOrder.ts";

const tab = (term_id: string, created_at_ms: number) => ({ term_id, created_at_ms });

test("puts ordered tabs first and the rest by creation", () => {
  const tabs = [tab("a", 1), tab("b", 2), tab("c", 3), tab("d", 4)];
  assert.deepEqual(orderTabs(tabs, ["c", "a", "gone"]).map((t) => t.term_id), ["c", "a", "b", "d"]);
  assert.deepEqual(orderTabs(tabs, []).map((t) => t.term_id), ["a", "b", "c", "d"]);
});

test("moves one id to a new index", () => {
  assert.deepEqual(moveId(["a", "b", "c"], "a", 2), ["b", "c", "a"]);
  assert.deepEqual(moveId(["a", "b", "c"], "c", 0), ["c", "a", "b"]);
  assert.deepEqual(moveId(["a", "b", "c"], "b", 9), ["a", "c", "b"]);
  const same = ["a", "b"];
  assert.equal(moveId(same, "a", 0), same);
  assert.equal(moveId(same, "x", 1), same);
});
