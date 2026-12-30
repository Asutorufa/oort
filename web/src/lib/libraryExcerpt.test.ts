import assert from "node:assert/strict";
import test from "node:test";
import { formatLibraryExcerpt } from "./libraryExcerpt.ts";

test("formatLibraryExcerpt extracts readable labels from Mermaid and drops %%{init}%% headers", () => {
  assert.equal(
    formatLibraryExcerpt(
      "mermaid",
      'flowchart TB subgraph Client ["客户端层"] A["Web 浏览器"] --> B["移动端 App"]',
    ),
    "客户端层 · Web 浏览器 · 移动端 App",
  );
  assert.equal(
    formatLibraryExcerpt("mermaid", "%%{ init: { 'theme': 'dark', 'themeVariables': { 'primaryColor': '#000' } } }%%"),
    "",
  );
  assert.equal(formatLibraryExcerpt("mermaid", "flowchart TD\n  A --> B"), "");
});

test("formatLibraryExcerpt strips HTML and SVG markup cleanly", () => {
  assert.equal(
    formatLibraryExcerpt("html", "<!doctype html><html><head><style>body{}</style></head><body><h1>Dashboard</h1><p>Live metrics</p></body></html>"),
    "Dashboard Live metrics",
  );
  assert.equal(formatLibraryExcerpt("svg", '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100'), "");
});

test("formatLibraryExcerpt cleans markdown syntax", () => {
  assert.equal(
    formatLibraryExcerpt("markdown", "# Architecture Notes\nSee [spec](https://example.com) for **details**."),
    "Architecture Notes See spec for details.",
  );
});
