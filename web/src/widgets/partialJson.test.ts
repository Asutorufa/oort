import assert from "node:assert/strict";
import { test } from "node:test";
import { parsePartialJson } from "./partialJson.ts";

test("closes what is still open", () => {
  assert.deepEqual(parsePartialJson('{"widget_type":"quiz","title":"Basi'), { widget_type: "quiz", title: "Basi" });
  assert.deepEqual(parsePartialJson('{"data":{"rows":[{"a":1},{"a":'), { data: { rows: [{ a: 1 }, {}] } });
  assert.deepEqual(parsePartialJson('{"a":["x\\'), { a: ["x"] });
});

test("leaves out what may still change", () => {
  assert.deepEqual(parsePartialJson('{"y":39'), {});
  assert.deepEqual(parsePartialJson('{"y":[3950,38'), { y: [3950] });
  assert.deepEqual(parsePartialJson('{"y":12.'), {});
  assert.deepEqual(parsePartialJson('{"on":tr'), {});
  assert.deepEqual(parsePartialJson('{"a":1,"b'), { a: 1 });
  assert.deepEqual(parsePartialJson('{"a":1,"b":'), { a: 1 });
  assert.equal(parsePartialJson(""), undefined);
});

test("every prefix of a document parses and the whole is exact", () => {
  const doc = JSON.stringify({ s: 'quote " \\ \n é 日本', n: -1.5e3, list: [true, false, null, { k: [] }] });
  for (let i = 1; i <= doc.length; i++) parsePartialJson(doc.slice(0, i));
  assert.deepEqual(parsePartialJson(doc), JSON.parse(doc));
});

test("a __proto__ key stays out", () => {
  const out = parsePartialJson('{"__proto__":{"x":1}}') as Record<string, unknown>;
  assert.equal(out.x, undefined);
});
