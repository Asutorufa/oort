import assert from "node:assert/strict";
import { test } from "node:test";
import { highlightRuns, looksLikeSecret } from "./projectDocText.ts";

test("highlightRuns splits by code points, CJK included", () => {
  const runs = highlightRuns("…認証フロー token rotation…", [
    [1, 3],
    [7, 12],
  ]);
  assert.deepEqual(runs, [
    { text: "…", hit: false },
    { text: "認証", hit: true },
    { text: "フロー ", hit: false },
    { text: "token", hit: true },
    { text: " rotation…", hit: false },
  ]);
  // Out-of-range or overlapping ranges are ignored.
  assert.deepEqual(highlightRuns("abc", [[2, 9]]), [{ text: "abc", hit: false }]);
});

test("looksLikeSecret flags env files, keys and certificates", () => {
  for (const n of [".env", ".env.local", "prod.env", "tls.key", "server.pem", "id_rsa", "dir/.npmrc"]) {
    assert.equal(looksLikeSecret(n), true, n);
  }
  for (const n of ["spec.md", "environment.md", "keys.md", "auth-spec-v2.pdf"]) {
    assert.equal(looksLikeSecret(n), false, n);
  }
});
