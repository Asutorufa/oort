import assert from "node:assert/strict";
import { test } from "node:test";
import { splitUnit } from "./labelUnit.ts";

test("a unit in parentheses leaves the label", () => {
  assert.deepEqual(splitUnit("单价（元/人/月）"), { label: "单价", unit: "元/人/月" });
  assert.deepEqual(splitUnit("房屋总价（万）"), { label: "房屋总价", unit: "万" });
  assert.deepEqual(splitUnit("每月投入（元）"), { label: "每月投入", unit: "元" });
  assert.deepEqual(splitUnit("每月投入（¥）"), { label: "每月投入", prefix: "¥" });
  assert.deepEqual(splitUnit("Monthly ($)"), { label: "Monthly", prefix: "$" });
  assert.deepEqual(splitUnit("Yearly return (%)"), { label: "Yearly return", unit: "%" });
  assert.deepEqual(splitUnit("Price (USD/month)"), { label: "Price", unit: "USD/month" });
});

test("other parentheses stay", () => {
  for (const label of ["贷款年限（含宽限期）", "Name (optional)", "Plan (beta)", "（元）", "Step (1)", "No unit"]) {
    assert.deepEqual(splitUnit(label), { label }, label);
  }
});
