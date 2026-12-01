import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { buildCanvasSrcdoc, renderMarkdownToHtml, type CanvasThemeTokens } from "./srcdoc.ts";

const TOKENS: CanvasThemeTokens = {
  bg: "#FFFFFF",
  surface: "#FAFAFB",
  text: "#18181B",
  textMuted: "#8E8E93",
  border: "rgba(0, 0, 0, 0.12)",
  accent: "#2F6B52",
};

describe("canvas srcdoc", () => {
  it("injects data-mode, theme CSS variables, and window.oort bridge into full HTML docs", () => {
    const html = buildCanvasSrcdoc({
      kind: "html",
      content: "<!doctype html><html><head><title>App</title></head><body><h1>Hi</h1></body></html>",
      mode: "dark",
      tokens: TOKENS,
      initialState: { count: 3 },
    });
    assert.ok(html.includes('data-mode="dark"'));
    assert.ok(html.includes("--accent: #2F6B52;"));
    assert.ok(html.includes("window.oort = {"));
    assert.ok(html.includes('{"count":3}'));
    assert.ok(html.includes("<h1>Hi</h1>"));
  });

  it("escapes closing script sequences in initialState", () => {
    const html = buildCanvasSrcdoc({
      kind: "html",
      content: "<p>test</p>",
      mode: "light",
      tokens: TOKENS,
      initialState: { x: "</script><script>alert(1)</script>" },
    });
    assert.ok(!html.includes("</script><script>alert(1)"));
    assert.ok(html.includes("\\u003c/script\\u003e"));
  });

  it("renders markdown headings, code fences, and tables", () => {
    const out = renderMarkdownToHtml("# Title\n\n| A | B |\n| - | - |\n| 1 | 2 |\n\n```js\nconst x = 1;\n```");
    assert.ok(out.includes("<h1>Title</h1>"));
    assert.ok(out.includes("<table>"));
    assert.ok(out.includes('<code class="language-js">const x = 1;</code>'));
  });
});
