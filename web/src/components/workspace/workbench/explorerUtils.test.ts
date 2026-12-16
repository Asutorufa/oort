import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { canDropInto, joinDir, parentDirOf, uniqueCopyName } from "./explorerUtils.ts";

describe("explorerUtils", () => {
  it("generates unique copy names preserving file extensions", () => {
    const existing = new Set(["app.ts", "app copy.ts", "app copy 2.ts", "docs", "docs copy"]);
    assert.equal(uniqueCopyName("other.ts", false, existing), "other.ts");
    assert.equal(uniqueCopyName("app.ts", false, existing), "app copy 3.ts");
    assert.equal(uniqueCopyName("docs", true, existing), "docs copy 2");
  });

  it("prevents dropping a folder into itself or a no-op parent", () => {
    const dir = { root: "", path: "src/utils", name: "utils", isDir: true };
    assert.equal(canDropInto(dir, "", "src", false), false);
    assert.equal(canDropInto(dir, "", "src/utils", false), false);
    assert.equal(canDropInto(dir, "", "src/utils/nested", false), false);
    assert.equal(canDropInto(dir, "", "lib", false), true);
    assert.equal(canDropInto(dir, "", "lib", true), false);
    assert.equal(parentDirOf("a/b/c.ts"), "a/b");
    assert.equal(joinDir("a/b", "c.ts"), "a/b/c.ts");
  });
});
