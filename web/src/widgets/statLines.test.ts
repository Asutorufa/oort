import assert from "node:assert/strict";
import { test } from "node:test";
import { statSegments } from "./statLines.ts";

test("computed bullet lists become figures, the prose stays", () => {
  const out = statSegments("当前参数：**{{ n }} 人**\n\n- 月度收入 MRR：**¥{{ n * 50 }}**\n- ARR: ¥{{ n * 600 | integer }}\n\n调整参数后联动。");
  assert.deepEqual(
    out.map((s) => s.kind),
    ["text", "stats", "text"],
  );
  assert.deepEqual(out[1], {
    kind: "stats",
    items: [
      { label: "月度收入 MRR", value: "¥{{ n * 50 }}" },
      { label: "ARR", value: "¥{{ n * 600 | integer }}" },
    ],
  });
});

test("ordinary lists are left alone", () => {
  for (const source of ["- one\n- two", "- note: plain words", "- total: {{ a }}\n- and then some advice", "```\n- x: {{ a }}\n```", "- {{ a }} apples"]) {
    assert.deepEqual(statSegments(source), [{ kind: "text", text: source }], source);
  }
});
