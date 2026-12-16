import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { computeVisibleWindow, shouldUpdateWindow } from "./virtualLines.ts";

describe("virtualLines helpers", () => {
  it("clamps visible window with overscan to totalLines", () => {
    assert.deepEqual(computeVisibleWindow(0, 400, 20, 50, 40), { start: 0, end: 50 });
    assert.deepEqual(computeVisibleWindow(2000, 400, 20, 1000, 40), { start: 60, end: 161 });
    assert.deepEqual(computeVisibleWindow(19800, 400, 20, 1000, 40), { start: 950, end: 1000 });
  });

  it("avoids updating window while scrolling within hysteresis margin", () => {
    const win = computeVisibleWindow(2000, 400, 20, 1000, 45);
    // Small scroll of 100px (5 lines) stays comfortably inside the 45-line overscan.
    assert.equal(shouldUpdateWindow(win, 2100, 400, 20, 1000, 15), false);
    // Large scroll of 800px (40 lines) crosses the margin and triggers a window update.
    assert.equal(shouldUpdateWindow(win, 2800, 400, 20, 1000, 15), true);
  });
});
