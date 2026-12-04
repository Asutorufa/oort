import assert from "node:assert/strict";
import { test } from "node:test";
import { batchRuns, contextArgs, parseBgRead, readableResult, toolHint, toolKind } from "./toolSummary.ts";

test("names what a call works on", () => {
  assert.equal(toolHint("read_file", { path: "src/a.rs", offset: 10, limit: 31 }), "src/a.rs · L10–40");
  assert.equal(toolHint("grep_files", { pattern: "TODO", path: "crates" }), '"TODO" · crates');
  assert.equal(toolHint("read_background_task", { task_id: "bg_1", offset: 32 }), "bg_1");
  assert.equal(toolHint("weird", { a: 1, b: "first string" }), "first string");
  assert.equal(toolHint("current_time", {}), "");
  assert.equal(toolKind("github__create_issue"), "mcp");
  assert.equal(toolKind("read_file"), "file");
});

test("keeps short scalar arguments for the context bar", () => {
  assert.deepEqual(contextArgs({ task_id: "bg_1", wait_secs: 5, body: "x".repeat(80), acp_locations: [] }, ["task_id"]), [["wait_secs", "5"]]);
});

test("reads background task output and unwraps text results", () => {
  const bg = parseBgRead('{"task_id":"bg_1","status":"running","exit_code":null,"offset":32,"next_offset":96,"total_bytes":96,"truncated_before_offset":false,"output":"tick"}');
  assert.equal(bg?.next_offset, 96);
  assert.equal(bg?.output, "tick");
  assert.equal(parseBgRead("plain"), null);
  assert.deepEqual(readableResult('{"output":"hi"}'), { text: "hi", json: false });
  assert.deepEqual(readableResult('{"a":1}'), { text: '{\n  "a": 1\n}', json: true });
  assert.deepEqual(readableResult("plain"), { text: "plain", json: false });
});

test("folds three or more consecutive calls of one tool", () => {
  const c = (name: string) => ({ name });
  const runs = batchRuns([c("a"), c("a"), c("a"), c("b"), c("a"), c("a")]);
  assert.deepEqual(runs.map((r) => r.length), [3, 1, 1, 1]);
  assert.deepEqual(batchRuns([c("x"), c("x"), c("x")], 3, ["x"]).length, 3);
});
