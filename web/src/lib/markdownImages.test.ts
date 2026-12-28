import assert from "node:assert/strict";
import { test } from "node:test";
import { attachmentBaseUrl, imageKey, imageName, inlineAttachmentHref, isAttachmentHref, markdownImages } from "./markdownImages.ts";

const urls = (text: string) => markdownImages(text).map((i) => i.url);

test("images are found in the order they are written", () => {
  assert.deepEqual(markdownImages('Here:\n\n![A cat](https://x.test/cat.png) and ![](/api/attachments/1 "Title")\n\n- ![b [c] \\] d](<my file.png>)'), [
    { url: "https://x.test/cat.png", alt: "A cat" },
    { url: "/api/attachments/1", alt: "" },
    { url: "my file.png", alt: "b [c] ] d" },
  ]);
  assert.deepEqual(urls("![a](https://x.test/a_(1).png?a=1&amp;b=2)\n| ![b](b.png) | ![c](c.png 'x') |"), ["https://x.test/a_(1).png?a=1&b=2", "b.png", "c.png"]);
});

test("what only looks like an image is none", () => {
  assert.deepEqual(urls("```md\n![a](a.png)\n```\n![b](b.png)\n\n> ~~~\n> ![c](c.png)\n> ~~~\n\nuse `![d](d.png)` or ``![e](`e.png)``"), ["b.png"]);
  assert.deepEqual(urls("\\![a](a.png) [b](b.png) ![c] (c.png)"), []);
  assert.deepEqual(urls("```inline``` ![a](a.png)"), ["a.png"]);
  // Still being written.
  assert.deepEqual(urls("![a](a.png)\n```\n![b](b.png)"), ["a.png"]);
  assert.deepEqual(urls("![a](https://x.test/a"), []);
  // A lone backtick does not hide the next paragraph.
  assert.deepEqual(urls("it`s\n\n![a](a.png)\n\nit`s"), ["a.png"]);
});

test("an image that is a link is left to the link", () => {
  assert.deepEqual(urls("[![badge](badge.svg)](https://ci.test) ![a](a.png)"), ["a.png"]);
});

test("schemes the renderer drops are left out", () => {
  assert.deepEqual(urls("![a](javascript:x) ![b](file:///b.png) ![c](data:image/png;base64,eA==) ![d](HTTPS://x.test/d.png)"), ["HTTPS://x.test/d.png"]);
});

test("many unfinished images take no time", () => {
  const from = performance.now();
  markdownImages("![a".repeat(5000) + "`".repeat(5000) + "![](".repeat(5000));
  assert.ok(performance.now() - from < 1000);
});

test("the address in the text is the one that is drawn", () => {
  assert.equal(imageKey("/図/a b.png"), imageKey("/%E5%9B%B3/a%20b.png"));
  assert.notEqual(imageKey("/a%2Fb.png"), imageKey("/a/b.png"));
  assert.equal(imageKey("/100%.png"), "/100%.png");
});

test("an image without a description is called like its file", () => {
  assert.equal(imageName({ url: "https://x.test/a%20b.png?w=1", alt: "" }), "a b.png");
  assert.equal(imageName({ url: "a.png", alt: "A" }), "A");
  assert.equal(imageName({ url: "https://x.test/", alt: "" }), undefined);
});

test("attachment links get inline=1 and normalize consistently", () => {
  assert.equal(isAttachmentHref("/api/attachments/att_123"), true);
  assert.equal(isAttachmentHref("/api/attachments/att_123?inline=1"), true);
  assert.equal(isAttachmentHref("/api/attachments/../secret"), false);
  assert.equal(isAttachmentHref("/api/attachments/"), false);
  assert.equal(isAttachmentHref("https://example.com/api/attachments/att_123"), false);
  assert.equal(isAttachmentHref(undefined), false);

  assert.equal(inlineAttachmentHref("/api/attachments/att_123"), "/api/attachments/att_123?inline=1");
  assert.equal(inlineAttachmentHref("/api/attachments/att_123?inline=1"), "/api/attachments/att_123?inline=1");
  assert.equal(inlineAttachmentHref("/api/attachments/att_123?foo=bar"), "/api/attachments/att_123?foo=bar&inline=1");
  assert.equal(inlineAttachmentHref("/api/attachments/att_123#sec"), "/api/attachments/att_123?inline=1#sec");
  assert.equal(inlineAttachmentHref("https://example.com/a.png"), "https://example.com/a.png");

  assert.equal(attachmentBaseUrl("/api/attachments/att_123?inline=1"), "/api/attachments/att_123");
  assert.equal(attachmentBaseUrl("/api/attachments/att_123?inline=1&foo=bar#sec"), "/api/attachments/att_123?foo=bar");
  assert.equal(imageKey("/api/attachments/att_123"), imageKey("/api/attachments/att_123?inline=1"));
});
