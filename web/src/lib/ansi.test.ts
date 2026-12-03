import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { parseAnsi, stripAnsi } from "./ansi.ts";

describe("parseAnsi", () => {
  it("styles SGR colors and resets", () => {
    const segs = parseAnsi("\x1b[1;32mok\x1b[0m plain");
    assert.deepEqual(segs, [
      { text: "ok", bold: true, fg: "var(--ansi-2)" },
      { text: " plain" },
    ]);
  });

  it("supports 256-color and truecolor", () => {
    assert.equal(parseAnsi("\x1b[38;5;196mx")[0].fg, "#ff0000");
    assert.equal(parseAnsi("\x1b[48;2;1;2;3mx")[0].bg, "#010203");
  });

  it("keeps the last write of a carriage-returned line", () => {
    assert.equal(stripAnsi("10%\r50%\r100%\ndone\r\n"), "100%\ndone\n");
  });

  it("drops cursor moves, titles and incomplete sequences", () => {
    assert.equal(stripAnsi("\x1b]0;title\x07a\x1b[2Kb\x1b[3"), "ab");
  });

  it("applies backspaces", () => {
    assert.equal(stripAnsi("lsx\b\n"), "ls\n");
  });
});
