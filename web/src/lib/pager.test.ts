import assert from "node:assert/strict";
import { test } from "node:test";
import { chatSide, nextSlide, offset, restingSlide, sideOf } from "./pager.ts";

test("pages stand above or below as their position says", () => {
  assert.equal(offset(0, 2), "-100%");
  assert.equal(offset(2, 2), "0%");
  assert.equal(offset(3, 2), "100%");
});

test("a new page comes in from the side of the one it replaces", () => {
  const s = nextSlide(restingSlide(0, false), 2, false);
  assert.equal(offset(2, s.from), "100%");
  const back = nextSlide(s, 1, false);
  assert.equal(offset(1, back.from), "-100%");
  assert.equal(offset(2, back.current), "100%");
});

test("nothing changed keeps the same slide, so rendering settles", () => {
  const s = restingSlide(1, false);
  assert.equal(nextSlide(s, 1, false), s);
});

test("pages under a cover swap without sliding", () => {
  const covered = nextSlide(restingSlide(2, false), 2, true);
  // Closing settings back to the page they were opened from, then to another one.
  for (const page of [2, 3]) {
    const s = nextSlide(covered, page, false);
    assert.equal(s.instant, true);
    assert.equal(offset(page, s.from), "0%");
  }
  assert.equal(nextSlide(nextSlide(covered, 2, false), 3, false).instant, false);
});

test("details come in the way the highlight went", () => {
  assert.equal(sideOf({ x: 10, y: 40 }, { x: 10, y: 120 }), "below");
  assert.equal(sideOf({ x: 10, y: 120 }, { x: 10, y: 40 }), "above");
  // A row of pills on a phone; pills of different heights do not turn it into a list.
  assert.equal(sideOf({ x: 10, y: 40 }, { x: 90, y: 42 }), "right");
  assert.equal(sideOf({ x: 10, y: 40 }, { x: 10, y: 40 }), null);
});

test("chats go the way of their rows, else of the list", () => {
  const chat = (id: string | null, isPrivate = false) => ({ id, isPrivate });
  const none = () => null;
  assert.equal(chatSide(chat("a"), chat("b"), ["a", "b"], none), "below");
  assert.equal(chatSide(chat("b"), chat("a"), ["a", "b"], none), "above");
  // Grouped by project the rows stand in another order than the list.
  const top = (id: string) => ({ a: 200, b: 100 })[id] ?? null;
  assert.equal(chatSide(chat("a"), chat("b"), ["a", "b"], top), "above");
  // One row is folded away.
  assert.equal(chatSide(chat("a"), chat("c"), ["a", "b", "c"], top), "below");
  assert.equal(chatSide(chat("a"), chat("gone"), ["a", "b"], top), null);
});

test("a new or private chat stands above the list", () => {
  const none = () => null;
  assert.equal(chatSide({ id: "a", isPrivate: false }, { id: "new", isPrivate: false }, ["a"], none), "above");
  assert.equal(chatSide({ id: null, isPrivate: false }, { id: "a", isPrivate: false }, ["a"], none), "below");
  assert.equal(chatSide({ id: "a", isPrivate: false }, { id: "private_1", isPrivate: true }, ["a"], none), "above");
  // Just created from the new-chat screen, or two new chats: nothing to slide past.
  assert.equal(chatSide({ id: "new", isPrivate: false }, { id: "b", isPrivate: false }, ["a"], none), null);
  assert.equal(chatSide({ id: null, isPrivate: false }, { id: null, isPrivate: true }, ["a"], none), null);
});
