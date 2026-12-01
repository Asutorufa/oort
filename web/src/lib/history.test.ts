import assert from "node:assert/strict";
import { test } from "node:test";
import type { MessagePage, SessionDetail } from "../api/types";
import { mergeSnapshot, prependPage } from "./history.ts";

const messages = (from: number, to: number) => Array.from({ length: to - from }, (_, i) => ({ seq: from + i }));
const window = (from: number, total: number) => ({ oldest_seq: from, total_count: total, has_more: from > 0 });
const snapshot = (from: number, to: number) => ({ id: "s", raw: messages(from, to), history: window(from, to) }) as unknown as SessionDetail;
const seqs = (d: SessionDetail) => d.raw.map((m) => m.seq);
const range = (from: number, to: number) => messages(from, to).map((m) => m.seq);

test("a newer snapshot keeps the older messages already loaded", () => {
  const merged = mergeSnapshot(snapshot(2, 10), snapshot(6, 12));
  assert.deepEqual(seqs(merged), range(2, 12));
  assert.deepEqual(merged.history, window(2, 12));
});

test("a snapshot that would leave a gap replaces the history", () => {
  assert.deepEqual(seqs(mergeSnapshot(snapshot(2, 5), snapshot(8, 12))), range(8, 12));
});

test("older pages are prepended once", () => {
  const page = { messages: messages(0, 4), ...window(0, 8) } as unknown as MessagePage;
  const once = prependPage(snapshot(4, 8), page);
  assert.deepEqual(seqs(once), range(0, 8));
  assert.equal(once.history.has_more, false);
  assert.equal(prependPage(once, page), once);
});
