import assert from "node:assert/strict";
import test from "node:test";
import {
  buildLibraryHref,
  buildLibraryMarkdownLink,
  detectWikiLinkTrigger,
  extractLibrarySection,
  locateSelectionAnchor,
  parseLibraryHref,
  slugifyHeading,
} from "./libraryLinks.ts";

test("parseLibraryHref parses whole-item, heading, and line-range links", () => {
  assert.deepEqual(parseLibraryHref("library:lib_abc"), { id: "lib_abc" });
  assert.deepEqual(parseLibraryHref("library:lib_abc#%E9%99%90%E6%B5%81%E7%AD%96%E7%95%A5"), {
    id: "lib_abc",
    heading: "限流策略",
    fragment: "%E9%99%90%E6%B5%81%E7%AD%96%E7%95%A5",
  });
  assert.deepEqual(parseLibraryHref("library:lib_abc#L12-L24"), {
    id: "lib_abc",
    lineStart: 12,
    lineEnd: 24,
    fragment: "L12-L24",
  });
  assert.deepEqual(parseLibraryHref("library:lib_abc#L5"), {
    id: "lib_abc",
    lineStart: 5,
    lineEnd: 5,
    fragment: "L5",
  });
  assert.equal(parseLibraryHref("https://example.com"), null);
  assert.equal(parseLibraryHref("library:"), null);
});

test("buildLibraryHref and buildLibraryMarkdownLink round-trip cleanly", () => {
  const href = buildLibraryHref("lib_1", { heading: "Rate Limiting (API)" });
  assert.equal(href, "library:lib_1#Rate%20Limiting%20%28API%29");
  assert.equal(parseLibraryHref(href)?.heading, "Rate Limiting (API)");

  assert.equal(
    buildLibraryMarkdownLink("See [Spec]", "lib_1", { lineStart: 10, lineEnd: 15 }),
    "[See \\[Spec\\]](library:lib_1#L10-L15)",
  );
});

test("extractLibrarySection extracts matching heading block and line ranges", () => {
  const doc = [
    "# Overview",
    "Intro paragraph.",
    "",
    "## Rate Limiting",
    "Token bucket with burst 50.",
    "### Redis Store",
    "Uses Lua scripts.",
    "",
    "## Auth",
    "JWT bearer tokens.",
  ].join("\n");

  const sec = extractLibrarySection(doc, parseLibraryHref("library:lib_1#rate-limiting")!);
  assert.equal(sec.heading, "Rate Limiting");
  assert.match(sec.text, /Token bucket/);
  assert.match(sec.text, /Redis Store/);
  assert.ok(!sec.text.includes("JWT bearer tokens"));

  const lines = extractLibrarySection(doc, parseLibraryHref("library:lib_1#L9-L10")!);
  assert.equal(lines.text, "## Auth\nJWT bearer tokens.");
  assert.equal(lines.lineStart, 9);
  assert.equal(lines.lineEnd, 10);
});

test("locateSelectionAnchor maps headings and paragraphs to anchors", () => {
  const doc = "# Intro\nHello world\n\n## 限流策略\n每秒 100 次请求\n超过返回 429";
  assert.deepEqual(locateSelectionAnchor(doc, "限流策略"), { heading: "限流策略" });
  assert.deepEqual(locateSelectionAnchor(doc, "每秒 100 次请求\n超过返回 429"), {
    lineStart: 5,
    lineEnd: 6,
  });
  assert.equal(slugifyHeading("限流策略 / v2"), "限流策略-v2");
});

test("detectWikiLinkTrigger finds [[query on current line only", () => {
  assert.deepEqual(detectWikiLinkTrigger("See [[架构", 8), { startOffset: 4, query: "架构" });
  assert.equal(detectWikiLinkTrigger("See [[done]] more", 17), null);
  assert.equal(detectWikiLinkTrigger("See [[\nnext", 11), null);
});
