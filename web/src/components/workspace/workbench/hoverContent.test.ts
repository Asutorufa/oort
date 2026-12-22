import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { splitHover } from "./hoverContent.ts";

describe("splitHover", () => {
  it("separates the signature from the documentation", () => {
    const gopls = "```go\nfunc f(a int) error\n```\n\n---\n\nDoes it.\n\n---\n\n[link](https://pkg.go.dev)";
    assert.deepEqual(splitHover(gopls), {
      signature: [{ language: "go", source: "func f(a int) error" }],
      doc: "Does it.\n\n---\n\n[link](https://pkg.go.dev)",
    });
  });

  it("takes several leading blocks, but none from the documentation", () => {
    const rust = "\n```rust\ndemo::shape\n```\n\n```rust\nfn area() -> f64\n```\n\n---\n\nText\n\n```\nexample\n```\n";
    const { signature, doc } = splitHover(rust);
    assert.deepEqual(signature.map((s) => s.source), ["demo::shape", "fn area() -> f64"]);
    assert.equal(doc, "Text\n\n```\nexample\n```");
  });

  it("copes with text only, longer fences, empty and unclosed blocks", () => {
    assert.deepEqual(splitHover("Just `text`"), { signature: [], doc: "Just `text`" });
    assert.deepEqual(splitHover("````md\n```\nx\n```\n````").signature, [{ language: "md", source: "```\nx\n```" }]);
    assert.deepEqual(splitHover("```go\n```\ndoc"), { signature: [], doc: "doc" });
    assert.deepEqual(splitHover("```go\nvar a int"), { signature: [{ language: "go", source: "var a int" }], doc: "" });
  });
});
