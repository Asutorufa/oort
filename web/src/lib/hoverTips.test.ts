import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { placeTip, tipLabel } from "./hoverTips.ts";

const rect = (left: number, top: number, width: number, height: number) => ({ left, top, width, height, right: left + width, bottom: top + height });
const vp = { width: 800, height: 600 };

describe("placeTip", () => {
  it("centres the tip above the control", () => {
    assert.deepEqual(placeTip(rect(100, 300, 30, 28), { width: 60, height: 24 }, vp), { left: 85, top: 270, side: "top" });
  });
  it("goes below when there is no room above", () => {
    assert.deepEqual(placeTip(rect(100, 4, 30, 28), { width: 60, height: 24 }, vp), { left: 85, top: 38, side: "bottom" });
  });
  it("stays inside the viewport at the edges", () => {
    assert.equal(placeTip(rect(0, 300, 20, 20), { width: 100, height: 24 }, vp).left, 6);
    assert.equal(placeTip(rect(780, 300, 20, 20), { width: 100, height: 24 }, vp).left, 694);
  });
});

describe("tipLabel", () => {
  it("prefers the title, then the aria-label", () => {
    assert.equal(tipLabel("Attach file", "Attach"), "Attach file");
    assert.equal(tipLabel(null, "Attach"), "Attach");
    assert.equal(tipLabel("  ", " "), null);
  });
});
