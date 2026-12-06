import assert from "node:assert/strict";
import { test } from "node:test";
import { buildDocxSrcdoc, sanitizeDocxHtml } from "./docx.ts";

test("keeps safe links and embedded images only", () => {
  const html =
    '<p><a href="https://example.com/?a=1&amp;b=2">ok</a> <a href="javascript:alert(1)">bad</a> <a href="#_Toc1">toc</a> <a href="mailto:x@example.com">m</a></p>' +
    '<img src="data:image/png;base64,AAAA" /><img src="https://tracker.example/p.gif" /><img src="data:text/html;base64,AAAA" />' +
    "<script>alert(1)</script><p>after</p>";
  assert.equal(
    sanitizeDocxHtml(html),
    '<p><a href="https://example.com/?a=1&amp;b=2">ok</a> <a>bad</a> <a href="#_Toc1">toc</a> <a href="mailto:x@example.com">m</a></p>' +
      '<img src="data:image/png;base64,AAAA" /><img /><img />' +
      "<p>after</p>",
  );
  assert.equal(sanitizeDocxHtml('<a href=" JAVASCRIPT:x">x</a>'), "<a>x</a>");
});

test("the frame document allows no scripts or remote loads", () => {
  const doc = buildDocxSrcdoc("<p>hi</p>", "dark");
  assert.match(doc, /content="default-src 'none'; img-src data:; style-src 'unsafe-inline'"/);
  assert.match(doc, /<body><main class="page"><p>hi<\/p><\/main><\/body>/);
  assert.match(doc, /<base target="_blank">/);
  assert.match(doc, /color-scheme:dark/);
});
