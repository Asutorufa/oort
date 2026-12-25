import assert from "node:assert/strict";
import { test } from "node:test";
import type { ShareTurn } from "../../api/share.ts";
import { chosenTurns, diagramsIn, fileStem, mermaidSources, turnLine } from "./sources.ts";

test("finds the diagrams of a snapshot once each", () => {
  const text = "Look:\n\n```mermaid\ngraph TD\n  A-->B\n```\n\n~~~mermaid\npie\n~~~\n```js\nmermaid()\n```";
  assert.deepEqual(mermaidSources(text), ["graph TD\n  A-->B", "pie"]);
  const canvas = { id: "c", title: "", kind: "mermaid" as const, version: 1, content: "pie\n", look: { mode: "light" as const, theme: "forest", surface: "tinted", lang: "en" } };
  const turns: ShareTurn[] = [{ seq: 1, role: "assistant", blocks: [{ type: "text", text }, { type: "canvas", call_id: "x", canvas }] }];
  assert.deepEqual(diagramsIn(turns), ["graph TD\n  A-->B", "pie"]);
});

test("a turn is told by its first words", () => {
  const turn = (blocks: ShareTurn["blocks"]): ShareTurn => ({ seq: 0, role: "user", blocks });
  assert.equal(turnLine(turn([{ type: "text", text: "## **Hello**\n\nthere" }])), "Hello there");
  assert.equal(turnLine(turn([{ type: "text", text: " " }, { type: "file", name: "a.pdf" }])), "a.pdf");
  assert.equal(turnLine(turn([{ type: "tool", name: "ls", is_error: false }])), null);
  assert.equal(turnLine(turn([{ type: "text", text: "あ".repeat(9) }]), 4), "ああああ…");
});

test("a choice of every turn is no choice", () => {
  assert.equal(chosenTurns([0, 1, 4], new Set([4, 1, 0])), null);
  assert.deepEqual(chosenTurns([0, 1, 4], new Set([4, 0])), [0, 4]);
});

test("file names keep letters of every script", () => {
  assert.equal(fileStem("猫 / Cats: 2!"), "猫-cats-2");
  assert.equal(fileStem("???"), "oort");
});
