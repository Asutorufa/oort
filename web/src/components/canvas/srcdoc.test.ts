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
    assert.ok(out.includes('<code class="hljs language-js">const x = 1;</code>'));
    assert.ok(out.includes('<div class="code-lang">js</div>'));
  });

  it("highlights markdown fenced code blocks when highlightCode is provided", () => {
    const md = "```ts\nconst x = 1;\n```";
    const html = renderMarkdownToHtml(md, (_code, lang) =>
      lang === "ts" ? '<span class="hljs-keyword">const</span> x = <span class="hljs-number">1</span>;' : null,
    );
    assert.match(html, /class="hljs language-ts"/);
    assert.match(html, /<span class="hljs-keyword">const<\/span>/);
    assert.match(html, /<div class="code-lang">ts<\/div>/);

    const fallback = renderMarkdownToHtml("```unknown\n<b>raw</b>\n```", () => null);
    assert.match(fallback, /&lt;b&gt;raw&lt;\/b&gt;/);

    const doc = buildCanvasSrcdoc({
      kind: "markdown",
      content: md,
      mode: "dark",
      tokens: TOKENS,
      highlightCode: (_code, lang) =>
        lang === "ts" ? '<span class="hljs-keyword">const</span> x = <span class="hljs-number">1</span>;' : null,
    });
    assert.ok(doc.includes(".hljs-keyword"));
    assert.ok(doc.includes('<span class="hljs-keyword">const</span>'));
  });

  it("injects ResizeObserver auto-resize script and omits 100vh on svg when autoResize is true", () => {
    const html = buildCanvasSrcdoc({
      kind: "svg",
      content: '<svg viewBox="0 0 100 50"><rect width="100" height="50"/></svg>',
      mode: "light",
      tokens: TOKENS,
      autoResize: true,
    });
    assert.ok(html.includes("oort:canvas:resize"));
    assert.ok(html.includes("ResizeObserver"));
    assert.ok(!html.includes("min-height: 100vh"));
  });

  it("sets html, body height: 100% for Canvas fragments and height: auto for autoResize inline widgets", () => {
    const canvasHtml = buildCanvasSrcdoc({
      kind: "html",
      content: '<div id="sc" style="height:100%;display:flex;flex-direction:column;overflow:hidden"><div style="flex:1;min-height:0;overflow-y:auto">content</div></div>',
      mode: "dark",
      tokens: TOKENS,
      autoResize: false,
    });
    assert.ok(canvasHtml.includes("html, body { height: 100%; }"));

    const inlineHtml = buildCanvasSrcdoc({
      kind: "html",
      content: "<div>compact card</div>",
      mode: "dark",
      tokens: TOKENS,
      autoResize: true,
    });
    assert.ok(inlineHtml.includes("html, body { height: auto; min-height: 0; }"));
    assert.ok(!inlineHtml.includes("de.scrollHeight"));

    const inlineFullDoc = buildCanvasSrcdoc({
      kind: "html",
      content: "<!doctype html><html><head><style>body { min-height: 100vh; }</style></head><body><div>card</div></body></html>",
      mode: "dark",
      tokens: TOKENS,
      autoResize: true,
    });
    assert.ok(inlineFullDoc.includes("oort-autoresize-reset"));
    assert.ok(inlineFullDoc.includes("height: auto !important; min-height: 0 !important;"));
  });

  it("injects touch-aware Point-to-Edit handlers with drag threshold and clear-pick message", () => {
    const html = buildCanvasSrcdoc({
      kind: "html",
      content: "<button id='go'>Go</button>",
      mode: "light",
      tokens: TOKENS,
    });
    assert.ok(html.includes("TOUCH_DRAG_THRESHOLD = 10"));
    assert.ok(html.includes('addEventListener("touchstart"'));
    assert.ok(html.includes('addEventListener("touchmove"'));
    assert.ok(html.includes('addEventListener("touchend"'));
    assert.ok(html.includes("oort:canvas:clear-pick"));
  });
});
