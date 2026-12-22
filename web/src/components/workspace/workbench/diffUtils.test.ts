import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { buildSplitRows, formatBytes, formatDiagnosticsPrompt, formatInlineReviewPrompt, formatSelectionRef, languageLabelFor } from "./diffUtils.ts";
import type { DiffHunk, DiffLine } from "../../../api/workspaceWorkbench.ts";

describe("workspace workbench diffUtils", () => {
  it("pairs consecutive deletions and additions into side-by-side rows", () => {
    const lines: DiffLine[] = [
      { kind: "context", old_line: 1, new_line: 1, text: "fn a() {}" },
      { kind: "del", old_line: 2, text: "old1" },
      { kind: "add", new_line: 2, text: "new1" },
      { kind: "add", new_line: 3, text: "new2" },
      { kind: "context", old_line: 3, new_line: 4, text: "fn b() {}" },
    ];
    const rows = buildSplitRows(lines);
    assert.equal(rows.length, 4);
    assert.equal(rows[0].left?.text, "fn a() {}");
    assert.equal(rows[0].right?.text, "fn a() {}");
    assert.equal(rows[1].left?.text, "old1");
    assert.equal(rows[1].right?.text, "new1");
    assert.equal(rows[2].left, null);
    assert.equal(rows[2].right?.text, "new2");
    assert.equal(rows[3].left?.text, "fn b() {}");
  });

  it("formats selection references for single and multi-line ranges", () => {
    assert.equal(formatSelectionRef("crates/server/src/auth.rs", 42, 46), "@crates/server/src/auth.rs:L42-L46");
    assert.equal(formatSelectionRef("src/app.ts", 10, 10, "web"), "@web/src/app.ts:L10");
    assert.equal(formatSelectionRef("a.rs", 20, 12), "@a.rs:L12-L20");
  });

  it("formats inline review prompts with hunk header", () => {
    const hunk: DiffHunk = {
      index: 0,
      header: "@@ -112,4 +112,8 @@ export function ChatSidePanes()",
      old_start: 112,
      old_count: 4,
      new_start: 112,
      new_count: 8,
      patch: "",
      lines: [],
    };
    const prompt = formatInlineReviewPrompt("web/src/views/ChatSidePanes.tsx", hunk, "Handle 409 reload");
    assert.ok(prompt.includes("@web/src/views/ChatSidePanes.tsx:L112-L119"));
    assert.ok(prompt.includes("Handle 409 reload"));
  });

  it("formats byte sizes and language labels", () => {
    assert.equal(formatBytes(512), "512 B");
    assert.equal(formatBytes(4300), "4.2 KB");
    assert.equal(languageLabelFor("crates/server/src/auth.rs"), "Rust");
    assert.equal(languageLabelFor("ChatSidePanes.tsx"), "TSX");
  });

  it("formats language server problems for the Agent", () => {
    const d = { line: 7, col: 1, end_line: 7, end_col: 4, severity: "error" as const, message: "mismatched types\n" };
    assert.equal(
      formatDiagnosticsPrompt("src/a.rs", [{ ...d, source: "rustc", code: "E0308" }], "api"),
      "Fix this problem reported by the language server:\n- @api/src/a.rs:L7 error (rustc E0308): mismatched types",
    );
    assert.match(formatDiagnosticsPrompt("a.go", [d, { ...d, line: 9 }]), /^Fix these problems[^]*L7 error: [^]*L9 error: /);
  });
});
