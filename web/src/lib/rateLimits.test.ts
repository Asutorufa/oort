import assert from "node:assert/strict";
import { test } from "node:test";
import { hasQuota, quotaLevel, quotaWindows, windowSpan } from "./rateLimits.ts";

test("window lengths read as minutes, hours or days", () => {
  assert.deepEqual(windowSpan(300), { n: 5, unit: "h" });
  assert.deepEqual(windowSpan(10080), { n: 7, unit: "d" });
  assert.deepEqual(windowSpan(45), { n: 45, unit: "m" });
  assert.equal(windowSpan(null), null);
});

test("the fullest window or a reached limit sets the level", () => {
  assert.equal(quotaLevel({ primary: { used_percent: 28 }, secondary: { used_percent: 12 } }), "ok");
  assert.equal(quotaLevel({ primary: { used_percent: 20 }, secondary: { used_percent: 81 } }), "warn");
  assert.equal(quotaLevel({ primary: { used_percent: 97 } }), "danger");
  assert.equal(quotaLevel({ primary: { used_percent: 10 }, reached: "rate_limit_reached" }), "danger");
});

test("only snapshots with windows or a reached limit are shown", () => {
  assert.equal(hasQuota(null), false);
  assert.equal(hasQuota({ plan_type: "plus" }), false);
  assert.equal(hasQuota({ secondary: { used_percent: 1 } }), true);
  assert.deepEqual(
    quotaWindows({ secondary: { used_percent: 1 }, primary: { used_percent: 2 } }).map((w) => w.which),
    ["primary", "secondary"],
  );
});
