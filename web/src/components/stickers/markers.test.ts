import assert from "node:assert/strict";
import { test } from "node:test";
import { parseLine, replaceInline, replaceMarkers, segments, withStickers } from "./markers.ts";

test("whole-line markers only in parseLine", () => {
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

test("parses inline markers alongside text", () => {
  assert.deepEqual(segments("你好！👋 [sticker:oort-basic/wave]"), [
    { kind: "text", text: "你好！👋" },
    { kind: "sticker", pack: "oort-basic", id: "wave" },
  ]);
  assert.deepEqual(segments("Hello [sticker:p/a] world [sticker:p/b]"), [
    { kind: "text", text: "Hello" },
    { kind: "sticker", pack: "p", id: "a" },
    { kind: "text", text: "world" },
    { kind: "sticker", pack: "p", id: "b" },
  ]);
  assert.deepEqual(segments("[sticker:p/a] [sticker:p/b]"), [
    { kind: "sticker", pack: "p", id: "a" },
    { kind: "sticker", pack: "p", id: "b" },
  ]);
});

test("skips markers inside inline code spans", () => {
  assert.deepEqual(segments("Use `[sticker:p/wave]` to wave"), [
    { kind: "text", text: "Use `[sticker:p/wave]` to wave" },
  ]);
  assert.deepEqual(segments("Use ``[sticker:p/wave]`` to wave"), [
    { kind: "text", text: "Use ``[sticker:p/wave]`` to wave" },
  ]);
  // Unmatched backtick is literal text, so following marker still parses.
  assert.deepEqual(segments("Unmatched ` [sticker:p/wave]"), [
    { kind: "text", text: "Unmatched `" },
    { kind: "sticker", pack: "p", id: "wave" },
  ]);
});

test("hides a marker that is still streaming (whole-line and inline)", () => {
  assert.deepEqual(segments("ok\n[sticker:p/wa", true), [{ kind: "text", text: "ok" }]);
  assert.deepEqual(segments("ok\n[sti", true), [{ kind: "text", text: "ok" }]);
  assert.deepEqual(segments("你好！👋 [sticker:oort-basic/wa", true), [{ kind: "text", text: "你好！👋" }]);
  assert.deepEqual(segments("你好！👋 [sti", true), [{ kind: "text", text: "你好！👋" }]);
  assert.deepEqual(segments("你好！👋 [sticker:p/a] [sti", true), [
    { kind: "text", text: "你好！👋" },
    { kind: "sticker", pack: "p", id: "a" },
  ]);
  assert.deepEqual(segments("see [docs", true), [{ kind: "text", text: "see [docs" }]);
  assert.deepEqual(segments("```\n[sticker:p/wa", true), [{ kind: "text", text: "```\n[sticker:p/wa" }]);
  assert.equal(segments("ok\n[sticker:p/wa", false).length, 1);
});

test("replaces markers with labels", () => {
  assert.equal(replaceMarkers("a\n[sticker:p/x]", () => "[Hi]"), "a\n[Hi]");
  assert.equal(replaceMarkers("你好 [sticker:p/x] `[sticker:p/y]`", () => "[Hi]"), "你好 [Hi] `[sticker:p/y]`");
  assert.equal(replaceInline("a [sticker:p/x] b", () => "[Hi]"), "a [Hi] b");
});

test("a message carries its stickers on lines after the text", () => {
  const hi = { pack_id: "p", id: "hi" };
  assert.equal(withStickers("hello\nyou", [hi, { pack_id: "p", id: "yo" }]), "hello\nyou\n[sticker:p/hi]\n[sticker:p/yo]");
  assert.equal(withStickers("", [hi]), "[sticker:p/hi]");
  assert.equal(withStickers("hello", []), "hello");
  assert.deepEqual(
    segments(withStickers("hello", [hi])).map((s) => s.kind),
    ["text", "sticker"],
  );
});
