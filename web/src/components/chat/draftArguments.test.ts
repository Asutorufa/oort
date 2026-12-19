import assert from "node:assert/strict";
import { it } from "node:test";
import { lightArguments } from "./draftArguments.ts";

it("a plain call being written shows only its target", () => {
  assert.deepEqual(lightArguments({ target: ["path", "a.rs"], bytes: 4096 }), { path: "a.rs" });
  assert.deepEqual(lightArguments({ target: ["command", "cargo test"], bytes: 30 }), { command: "cargo test" });
  assert.deepEqual(lightArguments({ bytes: 0 }), {});
});
