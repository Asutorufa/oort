import assert from "node:assert/strict";
import { test } from "node:test";
import type { SessionNotice } from "../../api/types";
import { isLongNotice, placeNotices, type PlacedRow } from "./notices.ts";

const notice = (id: string, after_seq: number) => ({ id, after_seq }) as SessionNotice;
const user = (seq: number): PlacedRow => ({ kind: "user", seqs: [seq] });
const answer = (...seqs: number[]): PlacedRow => ({ kind: "assistant", seqs });
/** `inside` and `after` as `[row, ids]`. */
const place = (rows: PlacedRow[], notices: SessionNotice[], oldest = 0) => {
  const { inside, after } = placeNotices(rows, notices, oldest);
  const list = (m: Map<number, SessionNotice[]>) => [...m].map(([row, of]) => [row, of.map((n) => n.id).join()]);
  return { inside: list(inside), after: list(after) };
};

test("a notice belongs to the turn that has its message or starts right after it", () => {
  const rows = [user(0), answer(1, 2, 3), user(4), answer(5)];
  assert.deepEqual(place(rows, [notice("asked", 0), notice("a", 2), notice("b", 2), notice("end", 3), notice("next", 4)]), {
    inside: [
      [1, "asked,a,b,end"],
      [3, "next"],
    ],
    after: [],
  });
});

test("without an answer it stands on its own", () => {
  assert.deepEqual(place([user(0), user(1)], [notice("first", -1), notice("a", 0), notice("b", 1)]), {
    inside: [],
    after: [
      [-1, "first"],
      [0, "a"],
      [1, "b"],
    ],
  });
  assert.deepEqual(place([], [notice("first", -1)]).after, [[-1, "first"]]);
  assert.deepEqual(place([answer(0)], [notice("first", -1)]).inside, [[0, "first"]]);
});

test("a turn that has only begun takes the notices after the last message", () => {
  assert.deepEqual(place([user(0), answer()], [notice("a", 0)]).inside, [[1, "a"]]);
  // The new user message is not there yet: not the answer before it.
  assert.deepEqual(place([user(0), answer(1), answer()], [notice("old", 1), notice("new", 2)]).inside, [
    [1, "old"],
    [2, "new"],
  ]);
  // The message being written when it came up is not stored yet.
  assert.deepEqual(place([user(0), answer(1)], [notice("a", 2)]).inside, [[1, "a"]]);
});

test("notices of messages that are not loaded wait for them", () => {
  const rows = [answer(5), user(6)];
  assert.deepEqual(place(rows, [notice("old", 4), notice("a", 5), notice("b", 6)], 5), { inside: [[0, "a"]], after: [[1, "b"]] });
});

test("only long notices are folded", () => {
  assert.equal(isLongNotice("Heads up"), false);
  assert.equal(isLongNotice("one\ntwo\n"), false);
  assert.equal(isLongNotice("one\ntwo\nthree"), true);
  assert.equal(isLongNotice("x".repeat(201)), true);
});
