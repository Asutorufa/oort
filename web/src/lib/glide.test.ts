import assert from "node:assert/strict";
import { test } from "node:test";
import { pagesStill, placeAt, wayTo } from "./glide.ts";

const near = (a: number, b: number, by = 1e-6) => assert.ok(Math.abs(a - b) <= by, `${a} is not ${b}`);

test("a page starts where it is and ends exactly where it goes", () => {
  const way = wayTo({ at: 100, speed: 0 }, 0);
  assert.equal(way[0], 100);
  assert.equal(way.at(-1), 0);
  // About half a second, most of it in the first 300 ms, and no jump at the end.
  assert.ok(way.length > 20 && way.length < 45, String(way.length));
  assert.ok(Math.abs(way[18]) < 5);
  near(way.at(-2)!, 0, 0.1);
});

test("two pages that move together never part or overlap", () => {
  const leaving = wayTo({ at: 0, speed: 0 }, -100);
  const coming = wayTo({ at: 100, speed: 0 }, 0);
  assert.equal(leaving.length, coming.length);
  for (const [i, at] of coming.entries()) near(at - leaving[i], 100);
});

test("the speed is that of the way, so a page can turn back without a jolt", () => {
  const from = { at: 100, speed: 0 };
  const half = placeAt(from, 0, 0.1);
  near(half.speed, (placeAt(from, 0, 0.1001).at - placeAt(from, 0, 0.0999).at) / 0.0002, 0.01);
  const back = placeAt(half, 100, 0);
  near(back.at, half.at);
  near(back.speed, half.speed);
  assert.equal(wayTo(half, 100).at(-1), 100);
});

test("nothing has to wait while no page moves", async () => {
  await pagesStill();
});
