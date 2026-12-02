import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  citationDomain,
  citationSubtitle,
  collectTurnCitations,
  dedupeCitations,
  extractServerToolSources,
  groupCitationsByDomain,
} from "./citations.ts";

describe("citations helpers", () => {
  it("extracts domain and strips www prefix", () => {
    assert.equal(citationDomain({ url: "https://www.example.com/a/b", domain: "" }), "example.com");
    assert.equal(citationDomain({ url: "https://gu.sina.cn/x", domain: "gu.sina.cn" }), "gu.sina.cn");
  });

  it("deduplicates by trimmed URL and backfills richer metadata", () => {
    const out = dedupeCitations([
      { url: "https://gubatr.eastmoney.com/a", title: "" },
      { url: " https://gubatr.eastmoney.com/a ", title: "Gold Futures", snippet: "Latest price" },
      { url: "https://gu.sina.cn/b", title: "Sina" },
    ]);
    assert.equal(out.length, 2);
    assert.equal(out[0].title, "Gold Futures");
    assert.equal(out[0].snippet, "Latest price");
    assert.equal(out[1].url, "https://gu.sina.cn/b");
  });

  it("groups deduplicated citations by domain in first-seen order", () => {
    const groups = groupCitationsByDomain([
      { url: "https://gubatr.eastmoney.com/1", title: "" },
      { url: "https://quote.stockstar.com/1", title: "" },
      { url: "https://gubatr.eastmoney.com/2", title: "" },
      { url: "https://gubatr.eastmoney.com/1", title: "" },
    ]);
    assert.deepEqual(
      groups.map((g) => [g.domain, g.items.length]),
      [
        ["gubatr.eastmoney.com", 2],
        ["quote.stockstar.com", 1],
      ],
    );
  });

  it("falls back to concise URL path when title is missing or matches domain", () => {
    assert.equal(
      citationSubtitle({ url: "https://gubatr.eastmoney.com/news,600547,123.html", title: "" }),
      "/news,600547,123.html",
    );
    assert.equal(
      citationSubtitle({ url: "https://example.com/", title: "example.com", domain: "example.com" }),
      null,
    );
    assert.equal(
      citationSubtitle({ url: "https://example.com/article", title: "Gold Outlook" }),
      "Gold Outlook",
    );
  });

  it("collects and deduplicates citations across all assistant steps in a turn", () => {
    const citations = collectTurnCitations([
      {
        role: "assistant",
        content: [
          {
            kind: "text",
            text: "",
            citations: [
              { url: "https://gu.sina.cn/1", title: "" },
              { url: "https://quote.eastmoney.com/1", title: "" },
            ],
          },
        ],
      },
      {
        role: "tool",
        content: [{ kind: "text", text: "ignored", citations: [{ url: "https://ignored.test/1", title: "" }] }],
      },
      {
        role: "assistant",
        content: [
          {
            kind: "text",
            text: "Final answer",
            citations: [
              { url: "https://gu.sina.cn/1", title: "Sina Gold" },
              { url: "https://cls.cn/2", title: "CLS" },
            ],
          },
        ],
      },
    ]);
    assert.deepEqual(
      citations.map((c) => [c.url, c.title]),
      [
        ["https://gu.sina.cn/1", "Sina Gold"],
        ["https://quote.eastmoney.com/1", ""],
        ["https://cls.cn/2", "CLS"],
      ],
    );
  });

  it("extracts server tool action.sources and separates remaining input fields", () => {
    const { sources, restInput } = extractServerToolSources({
      type: "search",
      query: "今日金价",
      sources: [
        { url: "https://gu.sina.cn/1", title: "Sina" },
        { url: "https://gu.sina.cn/1" },
        { link: "https://gold.cngold.org/2", content: "snippet" },
      ],
    });
    assert.equal(sources.length, 2);
    assert.equal(sources[0].title, "Sina");
    assert.equal(sources[1].url, "https://gold.cngold.org/2");
    assert.equal(sources[1].snippet, "snippet");
    assert.deepEqual(restInput, { type: "search", query: "今日金价" });
  });
});
