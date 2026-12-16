import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { computeVisibleWindow, shouldUpdateWindow } from "./virtualLines.ts";

describe("virtualLines helpers", () => {
  it("clamps visible window with overscan to totalLines", () => {
    assert.deepEqual(computeVisibleWindow(0, 400, 20, 50, 40), { start: 0, end: 50 });
    assert.deepEqual(computeVisibleWindow(2000, 400, 20, 1000, 40), { start: 60, end: 161 });
    assert.deepEqual(computeVisibleWindow(19800, 400, 20, 1000, 40), { start: 950, end: 1000 });
  });

  it("virtualizes medium-sized files with compact default overscan", () => {
    assert.deepEqual(computeVisibleWindow(2000, 400, 20, 300), { start: 70, end: 151 });
  });

  it("avoids updating window while scrolling within hysteresis margin", () => {
    const win = computeVisibleWindow(2000, 400, 20, 2000, 150);
    // Small scroll of 400px (20 lines) stays comfortably inside the 150-line overscan.
    assert.equal(shouldUpdateWindow(win, 2400, 400, 20, 2000, 60), false);
    // Large scroll of 2400px (120 lines) crosses the margin and triggers a window update.
    assert.equal(shouldUpdateWindow(win, 4400, 400, 20, 2000, 60), true);
  });
});
