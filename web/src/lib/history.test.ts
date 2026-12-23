import assert from "node:assert/strict";
import { test } from "node:test";
import type { MessagePage, RawMessage, SessionDetail, ToolResult } from "../api/types";
import { mergeSnapshot, prependPage, pruneFinishedTools } from "./history.ts";

const messages = (from: number, to: number) => Array.from({ length: to - from }, (_, i) => ({ seq: from + i }));
const window = (from: number, total: number) => ({ oldest_seq: from, total_count: total, has_more: from > 0 });
/** Every odd seq is a model call. */
const calls = (from: number, to: number) => messages(from, to).filter((m) => m.seq % 2 === 1);
const snapshot = (from: number, to: number) =>
  ({
    id: "s",
    raw: messages(from, to),
    history: window(from, to),
    usage: { per_turn: calls(from, to), total: { calls: calls(0, to).length } },
  }) as unknown as SessionDetail;
const callSeqs = (d: SessionDetail) => d.usage.per_turn.map((c) => c.seq);
const seqs = (d: SessionDetail) => d.raw.map((m) => m.seq);
const range = (from: number, to: number) => messages(from, to).map((m) => m.seq);

test("a newer snapshot keeps the older messages already loaded", () => {
  const merged = mergeSnapshot(snapshot(2, 10), snapshot(6, 12));
  assert.deepEqual(seqs(merged), range(2, 12));
  assert.deepEqual(merged.history, window(2, 12));
  // Overlapping calls appear once, and the totals are the new snapshot's.
  assert.deepEqual(callSeqs(merged), [3, 5, 7, 9, 11]);
  assert.equal(merged.usage.total.calls, 6);
});

test("a snapshot that would leave a gap replaces the history", () => {
  assert.deepEqual(seqs(mergeSnapshot(snapshot(2, 5), snapshot(8, 12))), range(8, 12));
});

test("older pages are prepended once", () => {
  const page = { messages: messages(0, 4), per_turn: calls(0, 4), ...window(0, 8) } as unknown as MessagePage;
  const once = prependPage(snapshot(4, 8), page);
  assert.deepEqual(seqs(once), range(0, 8));
  assert.equal(once.history.has_more, false);
  assert.deepEqual(callSeqs(once), [1, 3, 5, 7]);
  assert.equal(once.usage.total.calls, 4);
  assert.equal(prependPage(once, page), once);
});

test("pruneFinishedTools keeps uncommitted results and drops committed ones", () => {
  const r1: ToolResult = { kind: "tool_result", tool_call_id: "c1", name: "run_command", content: "ok", is_error: false };
  const r2: ToolResult = { kind: "tool_result", tool_call_id: "c2", name: "run_command", content: "err", is_error: true };
  const finished = { c1: r1, c2: r2 };
  const noneRaw = [{ seq: 0, role: "assistant", content: [] }] as unknown as RawMessage[];
  assert.equal(pruneFinishedTools(finished, noneRaw), finished);

  const partialRaw = [{ seq: 1, role: "tool", content: [r1] }] as unknown as RawMessage[];
  assert.deepEqual(pruneFinishedTools(finished, partialRaw), { c2: r2 });

  const allRaw = [{ seq: 1, role: "tool", content: [r1, r2] }] as unknown as RawMessage[];
  assert.deepEqual(pruneFinishedTools(finished, allRaw), {});

  const empty = {};
  assert.equal(pruneFinishedTools(empty, allRaw), empty);
});
