import assert from "node:assert/strict";
import { test } from "node:test";
import { parseLine, replaceInline, replaceMarkers, segments } from "./markers.ts";

test("whole-line markers only", () => {
  assert.deepEqual(parseLine("  [sticker:cat-memes/side_eye] "), { pack: "cat-memes", id: "side_eye" });
  assert.equal(parseLine("look [sticker:a/b]"), null);
  assert.equal(parseLine("[sticker:../b]"), null);
});

test("splits prose and stickers, skipping code blocks", () => {
  const s = segments("Hi!\n\n[sticker:p/wave]\nmore\n```\n[sticker:p/x]\n```");
  assert.deepEqual(
    s.map((x) => x.kind),
    ["text", "sticker", "text"],
  );
  assert.equal(s[2].kind === "text" && s[2].text.includes("[sticker:p/x]"), true);
});

test("hides a marker that is still streaming", () => {
  assert.deepEqual(segments("ok\n[sticker:p/wa", true), [{ kind: "text", text: "ok" }]);
  assert.deepEqual(segments("ok\n[sti", true), [{ kind: "text", text: "ok" }]);
  assert.equal(segments("ok\n[sticker:p/wa", false).length, 1);
});

test("replaces markers with labels", () => {
  assert.equal(replaceMarkers("a\n[sticker:p/x]", () => "[Hi]"), "a\n[Hi]");
  assert.equal(replaceInline("a [sticker:p/x] b", () => "[Hi]"), "a [Hi] b");
});
