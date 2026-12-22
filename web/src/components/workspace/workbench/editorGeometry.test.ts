import assert from "node:assert/strict";
import { test } from "node:test";
import { popoverStyle } from "./editorGeometry.ts";

test("popovers open below their line, or above it near the bottom", () => {
  const wrap = { width: 600, height: 400 };
  const size = { width: 300, height: 200 };
  assert.deepEqual(popoverStyle(wrap, { top: 40, bottom: 60 }, 100, size), { left: 100, top: 64, maxHeight: 200 });
  assert.deepEqual(popoverStyle(wrap, { top: 340, bottom: 360 }, 500, size), { left: 288, bottom: 64, maxHeight: 200 });
  // Little room on both sides: the larger one, with a scrollable height.
  assert.deepEqual(popoverStyle({ width: 200, height: 200 }, { top: 60, bottom: 80 }, 0, size), {
    left: 12,
    top: 84,
    maxHeight: 108,
  });
});
