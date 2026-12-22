import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  diagnosticsAt,
  EMPTY_NAV_HISTORY,
  extractWordAt,
  findNavTokenInLine,
  findWordInLine,
  isOwnLocation,
  lineTextAt,
  minimalReplacement,
  offsetForLineCol,
  otherLocations,
  pushNavJump,
  severityByLine,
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

  it("keeps short names and keywords for hover, but no numbers", () => {
    assert.deepEqual(findWordInLine("let x = 42;", 4), { start: 4, end: 5, text: "x" });
    assert.equal(findWordInLine("let x = 42;", 0)?.text, "let");
    assert.equal(findWordInLine("let x = 42;", 8), null);
    assert.equal(findWordInLine("let x = 42;", 99), null);
  });

  it("recognizes a definition that is the cursor's own place", () => {
    const at = { root: "", path: "a.rs", line: 3, col: 6, symbol: "foo" };
    const own = { root: "", path: "a.rs", line: 3, col: 4 };
    assert.equal(isOwnLocation([own], at), true);
    assert.equal(isOwnLocation([], at), false);
    // A use on the line of the definition still jumps.
    assert.equal(isOwnLocation([own], { ...at, col: 20 }), false);
    assert.equal(isOwnLocation([own, { ...own, path: "b.rs" }], at), false);
  });

  it("leaves the place the cursor is at out of the references", () => {
    const at = { root: "", path: "a.rs", line: 3, col: 6, symbol: "foo" };
    const own = { root: "", path: "a.rs", line: 3, col: 4 };
    const others = [{ ...own, col: 12 }, { ...own, line: 9 }, { ...own, path: "b.rs" }, { ...own, root: "lib" }];
    assert.deepEqual(otherLocations([own, ...others], at), others);
    assert.deepEqual(otherLocations([own], at), []);
  });

  it("reduces a new text to the part that changed", () => {
    const apply = (a: string, b: string) => {
      const r = minimalReplacement(a, b);
      return r ? a.slice(0, r.start) + r.text + a.slice(r.end) : a;
    };
    assert.deepEqual(minimalReplacement("a  b", "a b"), { start: 2, end: 3, text: "" });
    assert.equal(minimalReplacement("same", "same"), null);
    for (const [a, b] of [["aaa", "aa"], ["", "x"], ["x", ""], ["foo bar", "foo\nbar"], ["abab", "ababab"]]) {
      assert.equal(apply(a, b), b);
    }
  });

  it("finds diagnostics by position and the worst one per line", () => {
    const d = (line: number, col: number, end_col: number, severity: "error" | "warning") => ({
      line, col, end_line: line, end_col, severity,
    });
    const all = [d(1, 5, 8, "warning"), d(1, 6, 6, "error"), d(2, 1, 2, "warning")];
    assert.equal(diagnosticsAt(all, 1).length, 2);
    assert.deepEqual(diagnosticsAt(all, 1, 7), [all[0]]);
    assert.deepEqual(diagnosticsAt(all, 1, 6), [all[0], all[1]]);
    assert.deepEqual(diagnosticsAt(all, 1, 8), []);
    assert.deepEqual([...severityByLine(all)], [[1, "error"], [2, "warning"]]);
  });
});
