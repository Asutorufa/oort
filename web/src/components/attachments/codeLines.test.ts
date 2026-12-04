import assert from "node:assert/strict";
import { test } from "node:test";
import { displaySource, highlightDiffLines, languageFor, MAX_HIGHLIGHT_BYTES, MAX_HIGHLIGHT_LINE, parseDiffLines, skipHighlight, splitLines, type HastNode } from "./codeLines.ts";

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

test("parses unified diff headers, hunks, additions, deletions, and context lines", () => {
  const diff = [
    "diff --git a/src/main.rs b/src/main.rs",
    "index 111..222 100644",
    "--- a/src/main.rs",
    "+++ b/src/main.rs",
    "@@ -1,3 +1,3 @@ fn main() {",
    " let a = 1;",
    "-let b = 2;",
    "+let b = 3;",
    "\\ No newline at end of file",
  ].join("\n");
  const lines = parseDiffLines(diff);
  assert.deepEqual(
    lines.map((l) => [l.kind, l.prefix, l.text]),
    [
      ["hunk", "", "diff --git a/src/main.rs b/src/main.rs"],
      ["meta", "", "index 111..222 100644"],
      ["hunk", "", "--- a/src/main.rs"],
      ["hunk", "", "+++ b/src/main.rs"],
      ["hunk", "", "@@ -1,3 +1,3 @@ fn main() {"],
      ["context", " ", "let a = 1;"],
      ["del", "-", "let b = 2;"],
      ["add", "+", "let b = 3;"],
      ["meta", "", "\\ No newline at end of file"],
    ],
  );
});

test("highlights old and new sides per hunk without leaking diff prefixes", () => {
  const diff = [
    "--- a/a.rs",
    "+++ b/a.rs",
    "@@ -1,2 +1,2 @@",
    " fn f() {",
    "-    let old = 1;",
    "+    let next = 2;",
  ].join("\n");
  const calls: string[] = [];
  const fakeHighlight = (source: string): HastNode[] => {
    calls.push(source);
    return [span("hljs-keyword", text(source))];
  };
  const lines = highlightDiffLines(diff, "rust", fakeHighlight);
  assert.deepEqual(calls, [
    "fn f() {\n    let next = 2;",
    "fn f() {\n    let old = 1;",
  ]);
  assert.equal(lines[0].tokens, null);
  assert.equal(lines[2].tokens, null);
  assert.deepEqual(lines[3].tokens, [span("hljs-keyword", text("fn f() {"))]);
  assert.deepEqual(lines[4].tokens, [span("hljs-keyword", text("    let old = 1;"))]);
  assert.deepEqual(lines[5].tokens, [span("hljs-keyword", text("    let next = 2;"))]);
});
