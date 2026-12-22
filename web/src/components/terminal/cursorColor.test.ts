import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { cursorColor } from "./cursorColor.ts";

const BG = "#141416";
const FG = "#f4f4f5";

describe("cursorColor", () => {
  it("replaces accents that vanish on the dark viewport", () => {
    assert.equal(cursorColor("#1C1B18", BG, FG), FG); // Observatory, light
    assert.equal(cursorColor("#18181B", BG, FG), FG); // Monochrome, light
    assert.equal(cursorColor("rebeccapurple", BG, FG), FG);
  });

  it("keeps the accent of every dark mode", () => {
    const css = readFileSync(new URL("../../theme/tokens.css", import.meta.url), "utf8");
    const accents = [...css.matchAll(/\[data-mode="dark"\] \{[^}]*?--accent: (#\w{6});/g)].map((m) => m[1]);
    assert.ok(accents.length >= 3);
    for (const accent of accents) assert.equal(cursorColor(accent, BG, FG), accent);
  });
});
