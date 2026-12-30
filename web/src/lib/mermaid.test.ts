import assert from "node:assert/strict";
import test from "node:test";
import {
  clearMermaidCache,
  getCachedMermaidSvg,
  hashString,
  mermaidCacheKey,
  renderMermaid,
  type MermaidApi,
} from "./mermaid.ts";

function createFakeMermaid(events: string[], delayMs = 10) {
  let active = 0;
  let maxConcurrent = 0;
  const api = {
    initialize(cfg: { themeVariables?: Record<string, unknown> }) {
      events.push(`init:${String(cfg.themeVariables?.tag ?? "")}`);
    },
    async parse(code: string) {
      events.push(`parse:${code}`);
      if (code === "BAD") throw new Error("syntax error");
    },
    async render(id: string, code: string) {
      active += 1;
      maxConcurrent = Math.max(maxConcurrent, active);
      events.push(`render-start:${id}:${code}`);
      await new Promise((r) => setTimeout(r, delayMs));
      events.push(`render-end:${id}:${code}`);
      active -= 1;
      return { svg: `<svg data-code="${code}"></svg>` };
    },
  } as unknown as MermaidApi;
  return { api, getMaxConcurrent: () => maxConcurrent };
}

test("renderMermaid serializes overlapping renders and assigns unique IDs", async () => {
  clearMermaidCache();
  const events: string[] = [];
  const fake = createFakeMermaid(events, 15);

  const p1 = renderMermaid(
    { code: "A-->B", themeVariables: { tag: "first" }, idPrefix: "test" },
    { load: async () => fake.api, cleanup: () => {} },
  );
  const p2 = renderMermaid(
    { code: "C-->D", themeVariables: { tag: "second" }, idPrefix: "test" },
    { load: async () => fake.api, cleanup: () => {} },
  );

  const [svg1, svg2] = await Promise.all([p1, p2]);
  assert.equal(svg1, '<svg data-code="A-->B"></svg>');
  assert.equal(svg2, '<svg data-code="C-->D"></svg>');
  assert.equal(fake.getMaxConcurrent(), 1);
  // First render finishes completely before second initialize runs.
  const end1 = events.findIndex((e) => e.startsWith("render-end:") && e.endsWith(":A-->B"));
  const init2 = events.indexOf("init:second");
  assert.ok(end1 >= 0 && init2 > end1, `expected render 1 to finish before init 2: ${events.join(", ")}`);
});

test("renderMermaid skips cancelled queued tasks and recovers after errors", async () => {
  clearMermaidCache();
  const events: string[] = [];
  const cleaned: string[] = [];
  const fake = createFakeMermaid(events, 10);
  let cancelledSecond = false;

  const p1 = renderMermaid(
    { code: "BAD", themeVariables: { tag: "bad" }, idPrefix: "err" },
    { load: async () => fake.api, cleanup: (id) => cleaned.push(id) },
  );
  const p2 = renderMermaid(
    { code: "SKIP", themeVariables: { tag: "skip" }, isCancelled: () => cancelledSecond },
    { load: async () => fake.api, cleanup: () => {} },
  );
  const p3 = renderMermaid(
    { code: "OK", themeVariables: { tag: "ok" }, cacheKey: mermaidCacheKey("light", "warm", "OK") },
    { load: async () => fake.api, cleanup: () => {} },
  );

  cancelledSecond = true;

  await assert.rejects(p1, /syntax error/);
  assert.equal(cleaned.length, 1);
  assert.equal(await p2, "");
  assert.equal(await p3, '<svg data-code="OK"></svg>');
  assert.ok(!events.some((e) => e.includes("SKIP")), "cancelled render should not invoke mermaid");
  assert.equal(getCachedMermaidSvg(mermaidCacheKey("light", "warm", "OK")), '<svg data-code="OK"></svg>');
});

test("hashString produces distinct stable keys for different documents", () => {
  const a = hashString("<html><body>diagram A</body></html>");
  const b = hashString("<html><body>diagram B</body></html>");
  assert.equal(a, hashString("<html><body>diagram A</body></html>"));
  assert.notEqual(a, b);
});
