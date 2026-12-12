import assert from "node:assert/strict";
import { test } from "node:test";
import { element, estimateTokens, splitHostBlocks } from "./hostBlocks.ts";

test("mode notices disappear and handoffs are taken out", () => {
  const text = '<session_mode mode="plan">\nread only\n</session_mode>\n\n<handoff_return from="s1" backend="codex_app_server" status="completed">\n<summary>\nDone & "dusted"\n</summary>\n<changes branch="a&quot;b" files="1" additions="2" deletions="0">\n- modified src/a b.rs (+2 -0)\n</changes>\n</handoff_return>\n\nreview it';
  const { handoff, rest } = splitHostBlocks(text);
  assert.equal(rest, "review it");
  assert.equal(handoff?.kind, "return");
  assert.equal(handoff?.from, "s1");
  assert.equal(element(handoff!.body, "summary")?.text, 'Done & "dusted"');
  assert.equal(element(handoff!.body, "changes")?.attrs.branch, 'a"b');
  assert.equal(element(handoff!.body, "open_items"), null);
});

test("ordinary text is left alone", () => {
  assert.deepEqual(splitHostBlocks(" hi <handoff_context> "), { handoff: null, rest: "hi <handoff_context>" });
});

test("tokens are estimated like the server does", () => {
  assert.equal(estimateTokens("abcd"), 1);
  assert.equal(estimateTokens("abcde"), 2);
  assert.equal(estimateTokens("日本語"), 3);
  assert.equal(estimateTokens("éé"), 1);
});
