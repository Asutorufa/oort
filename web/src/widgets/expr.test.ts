import assert from "node:assert/strict";
import { test } from "node:test";
import { evaluate, sampleSeries } from "./expr.ts";

test("arithmetic, precedence and functions", () => {
  assert.equal(evaluate("1 + 2 * 3", {}), 7);
  assert.equal(evaluate("-2^2", {}), -4);
  assert.equal(evaluate("2^3^2", {}), 512);
  assert.equal(evaluate("(1 + 2) * 3 % 4", {}), 1);
  assert.equal(evaluate("round(pow(1 + rate / 100, years) * 100, 2)", { rate: 5, years: 2 }), 110.25);
  assert.equal(evaluate("max(1, min(9, 4), clamp(12, 0, 5))", {}), 5);
});

test("conditions, strings and form values", () => {
  assert.equal(evaluate("plan == 'pro' ? 20 : 5", { plan: "pro" }), 20);
  assert.equal(evaluate("if(on && n > 1, 'yes', 'no')", { on: true, n: 2 }), "yes");
  // Inputs hold strings.
  assert.equal(evaluate("a + b", { a: "2", b: 3 }), 5);
  assert.equal(evaluate("'x' + 1", {}), "x1");
  assert.equal(evaluate("金額 * 2", { 金額: 4 }), 8);
});

test("what cannot be computed is undefined, and nothing is reachable from outside", () => {
  for (const src of ["1 /", "unknown + 1", "1 / 0", "constructor", "toString()", "__proto__", "a.b", "x[0]", "alert(1)", "process", "(".repeat(100) + "1"]) {
    assert.equal(evaluate(src, {}), undefined, src);
  }
  assert.equal(evaluate("o", { o: { valueOf: () => 1 } }), undefined);
});

test("series are sampled over a range that may use variables", () => {
  assert.deepEqual(sampleSeries("x * m", { from: 0, to: "years" }, { m: 10, years: 3 }), [
    { x: 0, y: 0 },
    { x: 1, y: 10 },
    { x: 2, y: 20 },
    { x: 3, y: 30 },
  ]);
  assert.equal(sampleSeries("x", { from: 0, to: 1, step: 0.1 }, {}).length, 11);
  assert.ok(sampleSeries("x", { from: 0, to: 1e9 }, {}).length <= 201);
  assert.deepEqual(sampleSeries("x", { from: 5, to: 1 }, {}), []);
});
