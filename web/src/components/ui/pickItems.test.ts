import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { matchItems, stepRow } from "./pickItems.ts";

const items = [
  { value: "1", label: "deepseek", description: "deepseek-chat" },
  { value: "2", label: "deepseek-o", tag: "Disabled" },
  { value: "3", label: "Build box", description: "linux", group: "Nodes", keywords: "ci runner" },
];
const found = (q: string) => matchItems(items, q).map((m) => m.value);

describe("matchItems", () => {
  it("keeps everything without a query", () => {
    assert.equal(matchItems(items, "  "), items);
  });
  it("looks at the name, the line under it, the tag, the group and the keywords", () => {
    assert.deepEqual(found("DEEP"), ["1", "2"]);
    assert.deepEqual(found("chat"), ["1"]);
    assert.deepEqual(found("disabled"), ["2"]);
    assert.deepEqual(found("nodes"), ["3"]);
    assert.deepEqual(found("runner"), ["3"]);
  });
  it("wants every word, in any order", () => {
    assert.deepEqual(found("linux build"), ["3"]);
    assert.deepEqual(found("linux deepseek"), []);
  });
});

describe("stepRow", () => {
  it("goes around the ends", () => {
    assert.equal(stepRow(2, 1, 3), 0);
    assert.equal(stepRow(0, -1, 3), 2);
  });
  it("starts at the near end when nothing is active", () => {
    assert.equal(stepRow(-1, 1, 3), 0);
    assert.equal(stepRow(-1, -1, 3), 2);
    assert.equal(stepRow(-1, 1, 0), -1);
  });
});
