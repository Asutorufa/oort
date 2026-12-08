import assert from "node:assert/strict";
import { test } from "node:test";
import { displaySource, highlightHunkLines, languageFor, MAX_HIGHLIGHT_BYTES, MAX_HIGHLIGHT_LINE, skipHighlight, splitLines, type HastNode } from "./codeLines.ts";

const text = (value: string): HastNode => ({ type: "text", value });
const span = (name: string, ...children: HastNode[]): HastNode => ({ type: "element", tagName: "span", properties: { className: [name] }, children });

test("splits plain text and keeps empty lines", () => {
  assert.deepEqual(splitLines([text("a\n\nb")]), [[text("a")], [], [text("b")]]);
});

test("repeats a span on every line it covers, nested ones too", () => {
  const tree = [text("x "), span("hljs-comment", text("/* a\n"), span("hljs-doctag", text("b\nc")), text(" */")), text(" y")];
  assert.deepEqual(splitLines(tree), [
    [text("x "), span("hljs-comment", text("/* a"))],
    [span("hljs-comment", span("hljs-doctag", text("b")))],
    [span("hljs-comment", span("hljs-doctag", text("c")), text(" */")), text(" y")],
  ]);
});

test("normalizes line ends and drops the last newline only", () => {
  assert.equal(displaySource("a\r\nb\r\n"), "a\nb");
  assert.equal(displaySource("a\n\n"), "a\n");
});

test("skips colors for large files and very long lines", () => {
  assert.equal(skipHighlight("a", 1), false);
  assert.equal(skipHighlight("a", MAX_HIGHLIGHT_BYTES + 1), true);
  assert.equal(skipHighlight(`a\n${"x".repeat(MAX_HIGHLIGHT_LINE + 1)}`, 10), true);
});

test("maps file names to languages", () => {
  assert.equal(languageFor("src/Main.RS"), "rust");
  assert.equal(languageFor("a.svg"), "xml");
  assert.equal(languageFor("Makefile"), "makefile");
  assert.equal(languageFor("crates/foo/Makefile"), "makefile");
  assert.equal(languageFor("dir.rs/README"), null);
  assert.equal(languageFor("notes.txt"), null);
  assert.equal(languageFor("rs"), null);
});

test("highlights structured hunk lines per side, keeping block comments intact", () => {
  const calls: string[] = [];
  const fakeHighlight = (source: string) => {
    calls.push(source);
    return [span("hljs-comment", text(source))];
  };
  const tokens = highlightHunkLines(
    [
      { kind: "context", text: "/* a" },
      { kind: "del", text: "old */" },
      { kind: "add", text: "new */" },
    ],
    "rust",
    fakeHighlight,
  );
  assert.deepEqual(calls, ["/* a\nnew */", "/* a\nold */"]);
  assert.deepEqual(tokens, [
    [span("hljs-comment", text("/* a"))],
    [span("hljs-comment", text("old */"))],
    [span("hljs-comment", text("new */"))],
  ]);
  assert.deepEqual(highlightHunkLines([{ kind: "add", text: "x" }], "nope", () => null), [null]);
});
