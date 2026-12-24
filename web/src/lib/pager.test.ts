import assert from "node:assert/strict";
import { test } from "node:test";
import { comesFrom, nextSlide, offset, restingSlide } from "./pager.ts";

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
  assert.deepEqual(comesFrom({ x: 10, y: 40 }, { x: 10, y: 120 }, 24), { x: 0, y: 24 });
  assert.deepEqual(comesFrom({ x: 10, y: 120 }, { x: 10, y: 40 }, 24), { x: 0, y: -24 });
  // A row of pills on a phone; pills of different heights do not turn it into a list.
  assert.deepEqual(comesFrom({ x: 10, y: 40 }, { x: 90, y: 42 }, 24), { x: 24, y: 0 });
  assert.equal(comesFrom({ x: 10, y: 40 }, { x: 10, y: 40 }, 24), null);
});
