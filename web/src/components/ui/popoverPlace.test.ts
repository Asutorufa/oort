import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { place } from "./popoverPlace.ts";

const rect = (left: number, top: number, width: number, height: number) => ({ left, top, width, right: left + width, bottom: top + height });
const vp = { width: 1000, height: 800 };

describe("place", () => {
  it("sits above the anchor and is as tall as the room there", () => {
    const pos = place(rect(100, 600, 700, 100), { width: 384, height: 420 }, "top", "start", vp);
    assert.deepEqual(pos, { left: 100, bottom: 206, width: undefined, minWidth: 700, side: "top", maxHeight: 578 });
  });

  it("is no wider for a wide anchor than the cap, and keeps its end at that of the anchor", () => {
    const pos = place(rect(100, 100, 700, 36), { width: 240, height: 300 }, "auto", "end", vp, 360);
    assert.equal(pos.minWidth, 360);
    assert.equal(pos.left, 440);
  });

  it("stays inside a short viewport, sliding over the anchor", () => {
    const short = { width: 1000, height: 260 };
    for (const height of [80, 160, 420]) {
      const pos = place(rect(100, 140, 28, 28), { width: 384, height }, "top", "start", short);
      const top = short.height - pos.bottom! - Math.min(height, pos.maxHeight);
      assert.ok(top >= 16, `height ${height}: top ${top}`);
      assert.ok(pos.bottom! >= 16);
    }
  });

  it("does the same below the anchor", () => {
    const pos = place(rect(100, 700, 28, 28), { width: 200, height: 420 }, "bottom", "end", vp);
    assert.equal(pos.maxHeight, 160);
    assert.equal(pos.top! + pos.maxHeight, 784);
  });

  it("takes the anchor's width when stretched", () => {
    const pos = place(rect(100, 600, 700, 100), { width: 384, height: 300 }, "top", "stretch", vp);
    assert.equal(pos.width, 700);
    assert.equal(pos.left, 100);
  });

  it("lines up with a stretched anchor near the edges", () => {
    const pos = place(rect(10, 600, 370, 90), { width: 370, height: 300 }, "top", "stretch", { width: 390, height: 700 });
    assert.equal(pos.left, 10);
    assert.equal(pos.width, 370);
  });

  it("keeps the margin at the right edge", () => {
    assert.equal(place(rect(900, 100, 30, 30), { width: 384, height: 300 }, "auto", "start", vp).left, 600);
  });
});
