import assert from "node:assert/strict";
import { test } from "node:test";
import { fitScale, fitsClipboard, maxHeight, PNG_SCALE, stripScale } from "./scale.ts";

test("pictures are twice as large, unless no canvas could hold them", () => {
  assert.equal(fitScale(780, 4000), PNG_SCALE);
  assert.equal(fitScale(0, 0), PNG_SCALE);
  const tall = fitScale(780, 12_000);
  assert.ok(tall < PNG_SCALE && 12_000 * tall <= 16_000);
  assert.ok(maxHeight(false) * fitScale(780, maxHeight(false)) <= 16_000);
  const wide = fitScale(8000, 8000);
  assert.ok(8000 * wide * 8000 * wide <= 120_000_001);
});

test("a long conversation stays sharp in strips", () => {
  assert.equal(stripScale(760, 12_000), PNG_SCALE);
  assert.equal(stripScale(760, 75_000), PNG_SCALE);
  assert.ok(stripScale(760, maxHeight(true)) > 0.75);
  assert.ok(stripScale(760, 150_000) > 1.4);
  assert.ok(fitsClipboard({ width: 760, height: 30_000, scale: 2 }));
  assert.ok(!fitsClipboard({ width: 760, height: 40_000, scale: 2 }));
});
