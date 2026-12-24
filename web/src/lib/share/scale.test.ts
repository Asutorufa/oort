import assert from "node:assert/strict";
import { test } from "node:test";
import { fitScale, MAX_HEIGHT, PNG_SCALE } from "./scale.ts";

test("pictures are twice as large, unless no canvas could hold them", () => {
  assert.equal(fitScale(780, 4000), PNG_SCALE);
  assert.equal(fitScale(0, 0), PNG_SCALE);
  const tall = fitScale(780, 12_000);
  assert.ok(tall < PNG_SCALE && 12_000 * tall <= 16_000);
  assert.ok(MAX_HEIGHT * fitScale(780, MAX_HEIGHT) <= 16_000);
  const wide = fitScale(8000, 8000);
  assert.ok(8000 * wide * 8000 * wide <= 120_000_001);
});
