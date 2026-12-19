import assert from "node:assert/strict";
import test from "node:test";
import { needsOnboarding, parseUiMode, reconcileUiMode } from "./uiModeModel.ts";

test("parses only known modes", () => {
  assert.equal(parseUiMode("everyday"), "everyday");
  assert.equal(parseUiMode("workbench"), "workbench");
  for (const v of [null, undefined, "", "Everyday", 1]) assert.equal(parseUiMode(v), null);
});

test("the server's choice wins and a local-only choice is pushed up", () => {
  assert.deepEqual(reconcileUiMode("everyday", "workbench"), { mode: "everyday", chosen: true, push: null });
  assert.deepEqual(reconcileUiMode(null, "everyday"), { mode: "everyday", chosen: true, push: "everyday" });
  assert.deepEqual(reconcileUiMode(null, null), { mode: "workbench", chosen: false, push: null });
});

test("first-run choice only without a mode and without providers", () => {
  const fresh = { mode: "workbench" as const, chosen: false };
  assert.equal(needsOnboarding(fresh, true, 0), true);
  assert.equal(needsOnboarding(fresh, false, 0), false);
  assert.equal(needsOnboarding(fresh, true, null), false);
  assert.equal(needsOnboarding(fresh, true, 2), false);
  assert.equal(needsOnboarding({ ...fresh, chosen: true }, true, 0), false);
});
