import { describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  applyPatches,
  computeLineDiff,
  deriveCanvases,
  formatCanvasAnnotation,
  formatCanvasQuote,
  formatCanvasSelectionSuggestion,
  formatConsoleFixPrompt,
  inferCanvasKindFromPath,
  RENDER_CANVAS,
} from "./model.ts";
import type { RawMessage, ToolResult } from "../../api/types";
import { parsePartialJson } from "../../widgets/partialJson.ts";

describe("canvas model", () => {
  it("applies sequential search/replace patches and counts misses", () => {
    const base = "const rate = 0.045;\nconst years = 30;";
    const { content, failedCount } = applyPatches(base, [
      { search: "0.045", replace: "0.038" },
      { search: "missing-token", replace: "nope" },
      { search: "30", replace: "15" },
    ]);
    assert.equal(content, "const rate = 0.038;\nconst years = 15;");
    assert.equal(failedCount, 1);
  });

  it("derives version history v1 -> v2 -> v3 from raw messages and skips errored calls", () => {
    const raw: RawMessage[] = [
      {
        seq: 1,
        role: "assistant",
        usage: null,
        content: [
          {
            kind: "tool_call",
            id: "c1",
            name: RENDER_CANVAS,
            arguments: {
              id: "loan-calc",
              title: "Loan Calculator",
              kind: "html",
              content: "<h1>Loan</h1><p>Rate: 4.5%</p>",
            },
          },
        ],
      },
      {
        seq: 3,
        role: "assistant",
        usage: null,
        content: [
          {
            kind: "tool_call",
            id: "c2-err",
            name: RENDER_CANVAS,
            arguments: { id: "loan-calc", title: "Bad", patches: [] },
          },
          {
            kind: "tool_call",
            id: "c3",
            name: RENDER_CANVAS,
            arguments: {
              id: "loan-calc",
              title: "Loan Calculator v2",
              patches: [{ search: "4.5%", replace: "3.8%" }],
            },
          },
        ],
      },
    ];
    const results = new Map<string, ToolResult>([
      ["c1", { tool_call_id: "c1", content: "ok", is_error: false }],
      ["c2-err", { tool_call_id: "c2-err", content: "err", is_error: true }],
      ["c3", { tool_call_id: "c3", content: "ok", is_error: false }],
    ]);

    const docs = deriveCanvases(raw, [], results);
    assert.equal(docs.length, 1);
    assert.equal(docs[0].id, "loan-calc");
    assert.equal(docs[0].title, "Loan Calculator v2");
    assert.equal(docs[0].versions.length, 2);
    assert.equal(docs[0].versions[0].version, 1);
    assert.equal(docs[0].versions[1].version, 2);
    assert.equal(docs[0].versions[1].patched, true);
    assert.equal(docs[0].versions[1].content, "<h1>Loan</h1><p>Rate: 3.8%</p>");
  });

  it("includes streaming live drafts with partial JSON", () => {
    const docs = deriveCanvases(
      [],
      [
        {
          seq: 2,
          thinking: "",
          thinkingMs: null,
          thinkingStartedAt: null,
          firstDeltaAt: null,
          lastDeltaAt: null,
          parts: null,
          text: "",
          citations: [],
          serverTools: [],
          drafts: [
            {
              id: "live-1",
              name: RENDER_CANVAS,
              args: '{"id":"demo","title":"Demo App","kind":"html","content":"<div>Hello',
            },
          ],
        },
      ],
      new Map(),
      parsePartialJson,
    );
    assert.equal(docs.length, 1);
    assert.equal(docs[0].streaming, true);
    assert.equal(docs[0].versions[0].content, "<div>Hello");
  });

  it("computes line-by-line diffs cleanly", () => {
    const diff = computeLineDiff("a\nb\nc", "a\nB\nc\nd");
    assert.deepEqual(
      diff.map((l) => [l.kind, l.text]),
      [
        ["same", "a"],
        ["del", "b"],
        ["add", "B"],
        ["same", "c"],
        ["add", "d"],
      ],
    );
  });

  it("formats Point-to-Edit annotations and console fix prompts", () => {
    const note = formatCanvasAnnotation(
      "loan-calculator",
      2,
      "button.export-csv",
      '<button class="export-csv">Export</button>',
      "Make this button smaller.",
    );
    assert.equal(
      note,
      '[Canvas Annotation: loan-calculator (v2)]\nTarget: button.export-csv (`<button class="export-csv">Export</button>`)\nInstruction: Make this button smaller.',
    );

    const fix = formatConsoleFixPrompt("loan-calculator", 2, [
      { level: "error", message: "ReferenceError: x is not defined" },
    ]);
    assert.ok(fix.includes("[Canvas Runtime Error: loan-calculator (v2)]"));
    assert.ok(fix.includes("ReferenceError: x is not defined"));

    assert.equal(
      formatCanvasQuote("report", 3, "Line A\nLine B"),
      "[Canvas: report (v3)]\nLine A\nLine B",
    );
    assert.equal(
      formatCanvasSelectionSuggestion("report", 3, "Line A\nLine B", "Make this more concise."),
      "[Canvas Edit Suggestion: report (v3)]\nSelected text:\n> Line A\n> Line B\nInstruction: Make this more concise.",
    );
  });

  it("infers canvas kinds from local file paths", () => {
    assert.equal(inferCanvasKindFromPath("docs/report.md"), "markdown");
    assert.equal(inferCanvasKindFromPath("index.html"), "html");
    assert.equal(inferCanvasKindFromPath("diagram.SVG"), "svg");
    assert.equal(inferCanvasKindFromPath("flow.mmd"), "mermaid");
    assert.equal(inferCanvasKindFromPath("main.rs"), null);
  });

  it("renders ACP agents' wrapped canvas calls from the result's ui_call, patches included", () => {
    const wrap = (args: unknown) => ({ server: "oort", tool: RENDER_CANVAS, arguments: args });
    const create = { id: "cx", title: "Codex", kind: "html", content: "<p>v1</p>" };
    const patch = { id: "cx", title: "Codex", patches: [{ search: "v1", replace: "v2" }] };
    const raw: RawMessage[] = [
      {
        seq: 1,
        role: "assistant",
        usage: null,
        content: [
          { kind: "tool_call", id: "acp1_a", name: RENDER_CANVAS, arguments: wrap(create) },
          { kind: "tool_call", id: "acp1_b", name: RENDER_CANVAS, arguments: wrap(patch) },
        ],
      },
    ];
    // Without ui_call the wrapped arguments draw nothing.
    assert.equal(deriveCanvases(raw, [], new Map()).length, 0);
    const results = new Map<string, ToolResult>([
      ["acp1_a", { tool_call_id: "acp1_a", content: "ok", is_error: false, ui_call: { name: RENDER_CANVAS, arguments: create } }],
      ["acp1_b", { tool_call_id: "acp1_b", content: "ok", is_error: false, ui_call: { name: RENDER_CANVAS, arguments: patch } }],
    ]);
    const docs = deriveCanvases(raw, [], results);
    assert.equal(docs.length, 1);
    assert.equal(docs[0].versions.length, 2);
    assert.equal(docs[0].versions[1].content, "<p>v2</p>");
    assert.equal(docs[0].versions[1].callId, "acp1_b");
    assert.ok(docs[0].versions[1].patched);
  });

  it("turns a path call into a live file version with its kind inferred", () => {
    const raw: RawMessage[] = [
      {
        seq: 1,
        role: "assistant",
        usage: null,
        content: [
          { kind: "tool_call", id: "p1", name: RENDER_CANVAS, arguments: { id: "site", title: "Site", path: "web/index.html" } },
          { kind: "tool_call", id: "p2", name: RENDER_CANVAS, arguments: { id: "doc", title: "Doc", path: "notes.txt", kind: "markdown", root: "docs" } },
          { kind: "tool_call", id: "p3", name: RENDER_CANVAS, arguments: { id: "site", title: "Site", kind: "html", content: "<p>inline</p>" } },
        ],
      },
    ];
    const docs = deriveCanvases(raw, [], new Map());
    const site = docs.find((d) => d.id === "site")!;
    assert.deepEqual(site.versions[0].live, { path: "web/index.html" });
    assert.equal(site.versions[0].kind, "html");
    assert.equal(site.versions[0].content, "");
    // A later inline version is no longer live.
    assert.equal(site.versions[1].live, undefined);
    assert.equal(site.versions[1].content, "<p>inline</p>");
    const doc = docs.find((d) => d.id === "doc")!;
    assert.deepEqual(doc.versions[0].live, { path: "notes.txt", root: "docs" });
    assert.equal(doc.versions[0].kind, "markdown");
  });

  it("merges full-history server summaries with windowed raw messages, cache, and live drafts", () => {
    // Only v2 (a patch) is inside the loaded tail window; v1 and `old-chart` are outside `raw`.
    const raw: RawMessage[] = [
      {
        seq: 80,
        role: "assistant",
        usage: null,
        content: [
          {
            kind: "tool_call",
            id: "app_v2",
            name: RENDER_CANVAS,
            arguments: {
              id: "app",
              title: "App v2",
              patches: [{ search: "v1", replace: "v2" }],
            },
          },
          {
            kind: "tool_call",
            id: "full_v2",
            name: RENDER_CANVAS,
            arguments: {
              id: "report",
              title: "Report v2",
              kind: "markdown",
              content: "# Full v2",
            },
          },
        ],
      },
    ];
    const serverCanvases = [
      {
        id: "old-chart",
        title: "Old Chart",
        kind: "svg",
        latest_seq: 3,
        versions: [
          {
            version: 1,
            call_id: "old_c1",
            seq: 3,
            title: "Old Chart",
            kind: "svg",
            patched: false,
            patch_count: 0,
            failed_patches: 0,
          },
        ],
      },
      {
        id: "app",
        title: "App v2",
        kind: "html",
        latest_seq: 80,
        versions: [
          {
            version: 1,
            call_id: "app_v1",
            seq: 5,
            title: "App",
            kind: "html",
            patched: false,
            patch_count: 0,
            failed_patches: 0,
          },
          {
            version: 2,
            call_id: "app_v2",
            seq: 80,
            title: "App v2",
            kind: "html",
            patched: true,
            patch_count: 1,
            failed_patches: 0,
          },
        ],
      },
      {
        id: "report",
        title: "Report v2",
        kind: "markdown",
        latest_seq: 80,
        versions: [
          {
            version: 1,
            call_id: "full_v1",
            seq: 7,
            title: "Report",
            kind: "markdown",
            patched: false,
            patch_count: 0,
            failed_patches: 0,
          },
          {
            version: 2,
            call_id: "full_v2",
            seq: 80,
            title: "Report v2",
            kind: "markdown",
            patched: false,
            patch_count: 0,
            failed_patches: 0,
          },
        ],
      },
    ];

    // Before on-demand fetches: all 3 canvases appear with true version numbers.
    // `app` v2 does NOT patch an empty string; `report` v2 resolves locally from `raw`.
    const initial = deriveCanvases(raw, [], new Map(), parsePartialJson, serverCanvases, new Map());
    assert.deepEqual(
      initial.map((d) => [d.id, d.versions.length]),
      [
        ["old-chart", 1],
        ["app", 2],
        ["report", 2],
      ],
    );
    assert.equal(initial[0].versions[0].contentLoaded, false);
    assert.equal(initial[1].versions[0].contentLoaded, false);
    assert.equal(initial[1].versions[1].contentLoaded, false);
    assert.equal(initial[1].versions[1].content, "");
    assert.equal(initial[2].versions[0].contentLoaded, false);
    assert.equal(initial[2].versions[1].contentLoaded, true);
    assert.equal(initial[2].versions[1].content, "# Full v2");

    // Once `app_v1` arrives in the cache, `app_v2` (a patch in `raw`) resolves locally too!
    const cache = new Map<string, string>([
      ["old_c1", "<svg/>"],
      ["app_v1", "<h1>v1</h1>"],
    ]);
    const loaded = deriveCanvases(raw, [], new Map(), parsePartialJson, serverCanvases, cache);
    assert.equal(loaded[0].versions[0].contentLoaded, true);
    assert.equal(loaded[0].versions[0].content, "<svg/>");
    assert.equal(loaded[1].versions[0].contentLoaded, true);
    assert.equal(loaded[1].versions[1].contentLoaded, true);
    assert.equal(loaded[1].versions[1].content, "<h1>v2</h1>");

    // A live streaming patch on top of `app` gets v3 and patches against v2.
    const streaming = deriveCanvases(
      raw,
      [
        {
          seq: 82,
          thinking: "",
          thinkingMs: null,
          thinkingStartedAt: null,
          firstDeltaAt: null,
          lastDeltaAt: null,
          parts: null,
          text: "",
          citations: [],
          serverTools: [],
          drafts: [
            {
              id: "app_v3",
              name: RENDER_CANVAS,
              args: '{"id":"app","title":"App v3","patches":[{"search":"v2","replace":"v3"}]}',
            },
          ],
        },
      ],
      new Map(),
      parsePartialJson,
      serverCanvases,
      cache,
    );
    const app = streaming.find((d) => d.id === "app")!;
    assert.equal(app.versions.length, 3);
    assert.equal(app.versions[2].version, 3);
    assert.equal(app.versions[2].contentLoaded, true);
    assert.equal(app.versions[2].content, "<h1>v3</h1>");
  });
});
