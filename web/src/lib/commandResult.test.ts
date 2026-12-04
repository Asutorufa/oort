import assert from "node:assert/strict";
import { test } from "node:test";
import { commandHeadline, parseCommandResult } from "./commandResult.ts";

test("splits a run_command result into status, stdout, stderr and notes", () => {
  assert.deepEqual(parseCommandResult("sandbox: bwrap (offline)\nexit_code: 0, timed_out: false\n[stdout]\nok\n"), {
    exitCode: 0,
    timedOut: false,
    stdout: "ok\n",
    stderr: "",
    notes: "",
  });
  assert.deepEqual(
    parseCommandResult("sandbox: bwrap (offline)\nexit_code: 1, timed_out: false\n[stdout]\nFetching\n\n[stderr]\nerror: DNS\n\n[sandbox-blocked: network] retry with network"),
    { exitCode: 1, timedOut: false, stdout: "Fetching\n", stderr: "error: DNS\n", notes: "[sandbox-blocked: network] retry with network" },
  );
  assert.deepEqual(parseCommandResult("Timed out after 1s (process group killed).\nexit_code: null, timed_out: true\n[stderr]\nslow"), {
    exitCode: null,
    timedOut: true,
    stdout: "",
    stderr: "slow",
    notes: "",
  });
  assert.equal(parseCommandResult('{"task_id":"bg_1"}'), null);
  assert.equal(parseCommandResult(undefined), null);
});

test("shows the first line of a multi-line command", () => {
  assert.equal(commandHeadline("cargo test"), "cargo test");
  assert.equal(commandHeadline("set -e\ncargo test"), "set -e …");
});
