import assert from "node:assert/strict";
import test from "node:test";
import { BOT_TEMPLATES, botName, initial, nextSortOrder, sortBots, toneOf, uniqueName, withTone } from "./bots.ts";

test("roster keeps bots only, ordered", () => {
  const list = [
    { id: "a", name: "coder" },
    { id: "b", name: "zed", is_bot: true, sort_order: 1 },
    { id: "c", name: "amy", is_bot: true, sort_order: 1, display_name: "Amy" },
    { id: "d", name: "first", is_bot: true, sort_order: 0 },
  ];
  assert.deepEqual(sortBots(list).map((b) => b.id), ["d", "c", "b"]);
  assert.equal(nextSortOrder(list), 2);
  assert.equal(nextSortOrder([]), 0);
});

test("names", () => {
  assert.equal(botName({ id: "x", name: "mia", display_name: "  " }), "mia");
  assert.equal(botName({ id: "x", name: "mia", display_name: "Mia · Steward" }), "Mia · Steward");
  assert.equal(initial({ id: "x", name: "ミア" }), "ミ");
  assert.equal(uniqueName("Mia · Life Steward", []), "mia-life-steward");
  assert.equal(uniqueName("Mia", ["mia", "mia-2"]), "mia-3");
  assert.equal(uniqueName("ミア", []), "bot");
});

test("tone line is set, swapped and cleared", () => {
  const p = withTone("Help me.", "warm");
  assert.equal(p, "Tone: warm and concise.\nHelp me.");
  assert.equal(toneOf(p), "warm");
  const q = withTone(p, "playful");
  assert.equal(q, "Tone: playful and upbeat.\nHelp me.");
  assert.equal(withTone(q, null), "Help me.");
  assert.equal(withTone("", "professional"), "Tone: calm and professional.");
  assert.equal(toneOf("Help me."), null);
});

test("templates are distinct", () => {
  assert.equal(new Set(BOT_TEMPLATES.map((t) => t.id)).size, BOT_TEMPLATES.length);
});
