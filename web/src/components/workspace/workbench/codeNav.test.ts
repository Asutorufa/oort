import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  EMPTY_NAV_HISTORY,
  extractWordAt,
  findNavTokenInLine,
  lineTextAt,
  offsetForLineCol,
  pushNavJump,
  stepNavBack,
  stepNavForward,
} from "./codeNav.ts";

describe("codeNav helpers", () => {
  it("extracts identifiers at cursor and boundary offsets", () => {
    const src = "const value = computeScore(foo_bar);";
    assert.equal(extractWordAt(src, 17), "computeScore");
    assert.equal(extractWordAt(src, 26), "computeScore");
    assert.equal(extractWordAt(src, 27), "foo_bar");
    assert.equal(extractWordAt(src, 12), "");
  });

  it("finds navigable identifiers and import paths while skipping keywords", () => {
    const imp = "import { add } from './utils/math';";
    assert.deepEqual(findNavTokenInLine(imp, 10), { start: 9, end: 12, text: "add" });
    assert.deepEqual(findNavTokenInLine(imp, 24), { start: 21, end: 33, text: "./utils/math" });
    assert.equal(findNavTokenInLine(imp, 2), null); // "import" keyword
    assert.equal(findNavTokenInLine(imp, 6), null); // whitespace
  });

  it("maps 1-based line and column to text offsets", () => {
    const src = "first\nsecond line\nthird";
    assert.equal(lineTextAt(src, 2), "second line");
    assert.equal(offsetForLineCol(src, 1, 1), 0);
    assert.equal(offsetForLineCol(src, 2, 1), 6);
    assert.equal(offsetForLineCol(src, 2, 8), 13);
    assert.equal(offsetForLineCol(src, 2, 99), 17);
  });

  it("tracks back and forward navigation history", () => {
    let h = EMPTY_NAV_HISTORY;
    h = pushNavJump(
      h,
      { root: "", path: "src/a.ts", line: 10, col: 5 },
      { root: "", path: "src/b.ts", line: 2, col: 1 },
    );
    h = pushNavJump(
      h,
      { root: "", path: "src/b.ts", line: 2, col: 1 },
      { root: "", path: "src/c.ts", line: 42, col: 1 },
    );

    const b1 = stepNavBack(h);
    assert.equal(b1.target?.path, "src/b.ts");
    const b2 = stepNavBack(b1.state);
    assert.equal(b2.target?.path, "src/a.ts");
    assert.equal(stepNavBack(b2.state).target, null);

    const f1 = stepNavForward(b2.state);
    assert.equal(f1.target?.path, "src/b.ts");
  });
});
