import assert from "node:assert/strict";
import { test } from "node:test";
import { formatValueWithLocale, joinCurrency, normalizeAffixes, withUnit } from "./currency.ts";

test("CNY currency formatting uses narrow symbols and never places 元 before numbers", () => {
  for (const locale of ["en", "ja", "ko", "zh-CN"]) {
    const out = formatValueWithLocale(342000, { format: "currency", currency: "CNY", decimals: 0 }, locale);
    assert.ok(!out.includes("元"), `${locale}: ${out}`);
    assert.ok(!out.includes("CN¥"), `${locale}: ${out}`);
    assert.match(out, /^[¥￥]342,000$/);
  }
});

test("CJK word currency units follow the number and symbols precede it", () => {
  assert.equal(formatValueWithLocale(342000, { format: "integer", suffix: " 元" }, "ja"), "342,000 元");
  assert.equal(formatValueWithLocale(342000, { format: "currency", currency: "元", decimals: 0 }, "ja"), "342,000 元");
  assert.equal(formatValueWithLocale(12.5, { format: "currency", currency: "万元", decimals: 1 }, "en"), "12.5 万元");
  assert.equal(formatValueWithLocale(342000, { format: "integer", prefix: "元" }, "en"), "342,000 元");
  assert.equal(formatValueWithLocale(1500, { format: "integer", suffix: " ¥" }, "en"), "¥1,500");
  assert.equal(formatValueWithLocale(-1500, { format: "integer", prefix: "¥" }, "en"), "-¥1,500");
  assert.equal(formatValueWithLocale(1500, { format: "currency", currency: "RMB", decimals: 0 }, "en"), "¥1,500");
});

test("joinCurrency fixes misplaced currency symbols and CJK units in model text", () => {
  assert.equal(joinCurrency("元342,000"), "342,000 元");
  assert.equal(joinCurrency("元 342,000"), "342,000 元");
  assert.equal(joinCurrency("-元342,000"), "-342,000 元");
  assert.equal(joinCurrency("万元 12.5"), "12.5 万元");
  assert.equal(joinCurrency("元1,500/月"), "1,500 元/月");
  assert.equal(joinCurrency("1,500 ¥"), "¥1,500");
  assert.equal(joinCurrency("1,500¥"), "¥1,500");
  assert.equal(joinCurrency("-1,500 $"), "-$1,500");
  assert.equal(joinCurrency("¥ 1,500"), "¥1,500");
  assert.equal(joinCurrency("¥-1,500"), "-¥1,500");
  assert.equal(joinCurrency("342,000 元"), "342,000 元");
  assert.equal(joinCurrency("tokyo-1"), "tokyo-1");
});

test("withUnit and normalizeAffixes keep symbols prefixed and CJK units suffixed", () => {
  assert.equal(withUnit("1,500", "¥"), "¥1,500");
  assert.equal(withUnit("-1,500", "$"), "-$1,500");
  assert.equal(withUnit("1,500", "¥/月"), "¥1,500/月");
  assert.equal(withUnit("1,500", "元"), "1,500元");
  assert.equal(withUnit("19", "年"), "19年");
  assert.equal(withUnit("12", "%"), "12%");
  assert.equal(withUnit("1,500", "USD"), "1,500 USD");

  assert.deepEqual(normalizeAffixes(undefined, "¥"), { prefix: "¥", unit: undefined });
  assert.deepEqual(normalizeAffixes(undefined, "¥/月"), { prefix: "¥", unit: "/月" });
  assert.deepEqual(normalizeAffixes("元", undefined), { prefix: undefined, unit: "元" });
  assert.deepEqual(normalizeAffixes("万元", undefined), { prefix: undefined, unit: "万元" });
  assert.deepEqual(normalizeAffixes("$", "/mo"), { prefix: "$", unit: "/mo" });
});
