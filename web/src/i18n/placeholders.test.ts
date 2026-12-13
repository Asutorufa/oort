import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

// `translate` only interpolates `{{name}}`; a single-brace `{name}` is shown verbatim.
test("i18n messages use {{name}} placeholders, never {name}", () => {
  const dir = import.meta.dirname;
  const offenders: string[] = [];
  for (const file of readdirSync(dir)) {
    if (!file.endsWith(".ts") || file.endsWith(".test.ts")) continue;
    readFileSync(join(dir, file), "utf8")
      .split("\n")
      .forEach((line, i) => {
        if (/(^|[^{$])\{\w+\}(?!\})/.test(line) && /^\s*"[\w.-]+":/.test(line)) {
          offenders.push(`${file}:${i + 1}: ${line.trim()}`);
        }
      });
  }
  assert.deepEqual(offenders, []);
});
