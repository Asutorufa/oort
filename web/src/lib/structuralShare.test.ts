import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { reuseUnchanged } from "./structuralShare.ts";

describe("reuseUnchanged", () => {
  it("preserves top-level reference when payloads are deeply equal", () => {
    const prev = [
      { id: "s1", active: false, meta: { count: 2 } },
      { id: "s2", active: true, meta: { count: 5 } },
    ];
    const next = [
      { id: "s1", active: false, meta: { count: 2 } },
      { id: "s2", active: true, meta: { count: 5 } },
    ];
    const merged = reuseUnchanged(prev, next);
    assert.equal(merged, prev);
  });

  it("reuses unchanged item references when only one item changes", () => {
    const prev = [
      { id: "s1", active: false },
      { id: "s2", active: true },
    ];
    const next = [
      { id: "s1", active: false },
      { id: "s2", active: false },
    ];
    const merged = reuseUnchanged(prev, next);
    assert.notEqual(merged, prev);
    assert.equal(merged[0], prev[0]);
    assert.notEqual(merged[1], prev[1]);
    assert.deepEqual(merged[1], { id: "s2", active: false });
  });

  it("handles key additions, removals, and length changes", () => {
    const prev = { a: 1, b: 2 };
    assert.deepEqual(reuseUnchanged(prev, { a: 1 }), { a: 1 });
    assert.deepEqual(reuseUnchanged(prev, { a: 1, b: 2, c: 3 }), { a: 1, b: 2, c: 3 });
    assert.deepEqual(reuseUnchanged([1, 2], [1, 2, 3]), [1, 2, 3]);
  });
});
