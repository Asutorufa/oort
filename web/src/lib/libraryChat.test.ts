import assert from "node:assert/strict";
import test from "node:test";
import {
  collectLibrarySaveEvents,
  consumePendingChatLibraryItem,
  formatLibraryQuote,
  formatLibrarySuggestion,
  parseSaveLibraryToolResult,
  setPendingChatLibraryItem,
} from "./libraryChat.ts";

test("parseSaveLibraryToolResult parses created and updated outputs", () => {
  assert.deepEqual(
    parseSaveLibraryToolResult(
      'Created Library item "Architecture" (id=lib_123, kind=mermaid, path=AI / Arch, version=v1).',
    ),
    { id: "lib_123", title: "Architecture", kind: "mermaid", version: 1, updated: false },
  );
  assert.deepEqual(
    parseSaveLibraryToolResult(
      'Updated Library item "Release Plan" (id=lib_456, path=Work / Q2, version=v4).',
    ),
    { id: "lib_456", title: "Release Plan", kind: undefined, version: 4, updated: true },
  );
  assert.deepEqual(
    parseSaveLibraryToolResult(
      JSON.stringify({
        content: [
          {
            type: "text",
            text: 'Created Library item "Codex Note" (id=lib_789, kind=markdown, path=Inbox / General, version=v1).',
          },
        ],
      }),
    ),
    { id: "lib_789", title: "Codex Note", kind: "markdown", version: 1, updated: false },
  );
  assert.equal(parseSaveLibraryToolResult("Error: item not found"), null);
});

test("parseSaveLibraryToolResult copes with quotes, parentheses and commas in names", () => {
  assert.deepEqual(
    parseSaveLibraryToolResult(
      'Created Library item "The "big" plan (draft)" (id=lib_1, kind=markdown, path=Work (2026), Q1 / A, B (old), version=v3).',
    ),
    { id: "lib_1", title: 'The "big" plan (draft)', kind: "markdown", version: 3, updated: false },
  );
});

test("collectLibrarySaveEvents merges raw history and live steps while skipping errored calls", () => {
  const events = collectLibrarySaveEvents(
    [
      {
        seq: 1,
        role: "assistant",
        content: [
          { kind: "tool_call", id: "c1", name: "save_library_item", arguments: "{}" },
          { kind: "tool_call", id: "c2", name: "save_library_item", arguments: "{}" },
        ],
      },
      {
        seq: 2,
        role: "tool",
        content: [
          {
            kind: "tool_result",
            tool_call_id: "c1",
            content: 'Created Library item "Doc A" (id=lib_a, kind=markdown, path=Inbox / General, version=v1).',
            is_error: false,
          },
          {
            kind: "tool_result",
            tool_call_id: "c2",
            content: "Error: patch failed",
            is_error: true,
          },
        ],
      },
    ] as never,
    [
      {
        seq: 3,
        text: "",
        thinking: "",
        drafts: [],
        parts: [{ kind: "tool_call", id: "c3", name: "save_library_item", arguments: "{}" }],
      },
    ] as never,
    {
      c3: {
        kind: "tool_result",
        tool_call_id: "c3",
        content: 'Updated Library item "Doc A" (id=lib_a, path=Inbox / General, version=v2).',
        is_error: false,
      },
    },
  );

  assert.deepEqual(events, [
    { callId: "c1", itemId: "lib_a", title: "Doc A", kind: "markdown", version: 1, updated: false },
    { callId: "c3", itemId: "lib_a", title: "Doc A", kind: undefined, version: 2, updated: true },
  ]);
});

test("pending chat library item handoff consumes once and formats quote/suggestion", () => {
  setPendingChatLibraryItem("lib_99");
  assert.equal(consumePendingChatLibraryItem(), "lib_99");
  assert.equal(consumePendingChatLibraryItem(), null);

  assert.match(formatLibraryQuote("Spec", 2, "Line 1\nLine 2"), /From Library “Spec” \(v2\)/);
  assert.match(
    formatLibraryQuote("Spec", 2, "Line 1\nLine 2", { startLine: 10, endLine: 12 }),
    /From Library “Spec” \(v2, L10-L12\)/,
  );
  assert.match(formatLibrarySuggestion("lib_99", "Spec", 2, "old text", "tighten wording"), /id="lib_99"/);
  assert.match(
    formatLibrarySuggestion("lib_99", "Spec", 2, "old text", "tighten wording", { startLine: 5, endLine: 5 }),
    /\(id=lib_99, v2, L5\)/,
  );
});
