import assert from "node:assert/strict";
import test from "node:test";
import { BOT_GROUPS, BOT_TEMPLATES, botFolders, botName, initial, nextSortOrder, reorder, sortBots, toneOf, uniqueName, withPrimary, withTone } from "./bots.ts";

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

test("reorder moves a bot and writes only what changed", () => {
  const bots = [
    { id: "a", name: "a", is_bot: true, sort_order: 0 },
    { id: "b", name: "b", is_bot: true, sort_order: 1 },
    { id: "c", name: "c", is_bot: true, sort_order: 2 },
  ];
  // Make "c" the default: everything shifts down by one.
  assert.deepEqual(reorder(bots, "c", 0), [
    { id: "c", sort_order: 0 },
    { id: "a", sort_order: 1 },
    { id: "b", sort_order: 2 },
  ]);
  // Swap the last two: only they change.
  assert.deepEqual(reorder(bots, "b", 2), [
    { id: "c", sort_order: 1 },
    { id: "b", sort_order: 2 },
  ]);
  // Out of range clamps; unknown ids and no-op moves write nothing.
  assert.deepEqual(reorder(bots, "a", -3), []);
  assert.deepEqual(reorder(bots, "zz", 0), []);
  // Gapped or tied orders are made consecutive.
  const tied = [
    { id: "x", name: "x", sort_order: 0 },
    { id: "y", name: "y", sort_order: 0 },
  ];
  assert.deepEqual(reorder(tied, "x", 0), [{ id: "y", sort_order: 1 }]);
});

test("a bot's folders: one primary, legacy single root included", () => {
  const f = (path: string, is_primary = false) => ({ path, is_primary, read_only: false });
  assert.deepEqual(withPrimary([f("/a"), f("/b")]).map((x) => x.is_primary), [true, false]);
  assert.deepEqual(withPrimary([f("/a"), f("/b", true), f("/c", true)]).map((x) => x.is_primary), [false, true, false]);
  assert.deepEqual(withPrimary([]), []);
  assert.deepEqual(botFolders({ workspace_root: "/srv/notes" }), [f("/srv/notes", true)]);
  assert.deepEqual(botFolders({ workspace_root: "/b", workspace_roots: [f("/a"), f("/b", true)] }), [f("/a"), f("/b", true)]);
  assert.deepEqual(botFolders({ workspace_root: null }), []);
  assert.ok((BOT_GROUPS as readonly string[]).includes("workspace"));
});
