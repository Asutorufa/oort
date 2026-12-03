import assert from "node:assert/strict";
import { test } from "node:test";
import { parseSandboxRun } from "./sandboxRun.ts";

test("parses the sandbox header and blocked hint of a run_command result", () => {
  assert.deepEqual(parseSandboxRun("sandbox: bwrap (offline)\nexit_code: 0, timed_out: false"), { driver: "bwrap", network: "offline", blocked: null });
  assert.deepEqual(
    parseSandboxRun("Timed out after 1s\nsandbox: seatbelt (network)\nexit_code: null\n[sandbox-blocked: filesystem] retry"),
    { driver: "seatbelt", network: "network", blocked: "filesystem" },
  );
  assert.deepEqual(parseSandboxRun("sandbox: none (unsandboxed)\nexit_code: 1"), { driver: "none", network: "unsandboxed", blocked: null });
  assert.equal(parseSandboxRun("exit_code: 0, timed_out: false"), null);
  assert.equal(parseSandboxRun(undefined), null);
});
