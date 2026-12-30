import assert from "node:assert/strict";
import test from "node:test";
import type { LibraryTree } from "../api/library.ts";
import { existingScope, newNoteSection, sameScope, scopeOfItem, scopeParams, scopePath, type LibraryScope } from "./libraryScope.ts";

const tree = {
  notebooks: [
    { id: "inbox", name: "Inbox", is_inbox: true, sections: [{ id: "inbox-general", name: "General" }] },
    { id: "work", name: "Work", sections: [{ id: "s1", name: "Meetings" }, { id: "s2", name: "Plans" }] },
    { id: "bare", name: "Bare", sections: [] },
  ],
} as unknown as LibraryTree;
const work: LibraryScope = { mode: "notebook", notebookId: "work" };
const plans: LibraryScope = { mode: "section", notebookId: "work", sectionId: "s2" };

test("a scope asks for its own items only", () => {
  assert.deepEqual(scopeParams({ mode: "all" }), { notebook_id: undefined, section_id: undefined, pinned: false });
  assert.equal(scopeParams({ mode: "pinned" }).pinned, true);
  assert.equal(scopeParams({ mode: "inbox" }).notebook_id, "inbox");
  assert.equal(scopeParams(work).notebook_id, "work");
  assert.deepEqual(scopeParams(plans), { notebook_id: undefined, section_id: "s2", pinned: false });
});

test("a new note goes where the user is", () => {
  assert.equal(newNoteSection(tree, plans), "s2");
  assert.equal(newNoteSection(tree, work), "s1");
  assert.equal(newNoteSection(tree, { mode: "notebook", notebookId: "bare" }), undefined);
  assert.equal(newNoteSection(tree, { mode: "pinned" }), undefined);
});

test("an item is found in its section, or in the inbox", () => {
  assert.deepEqual(scopeOfItem({ notebook_id: "work", section_id: "s2" }), plans);
  assert.deepEqual(scopeOfItem({ notebook_id: "inbox", section_id: "inbox-general" }), { mode: "inbox" });
});

test("a scope that was deleted falls back to everything", () => {
  assert.deepEqual(existingScope(tree, plans), plans);
  assert.deepEqual(existingScope(tree, { mode: "section", notebookId: "work", sectionId: "gone" }), { mode: "all" });
  assert.deepEqual(existingScope(tree, { mode: "notebook", notebookId: "gone" }), { mode: "all" });
  // Unknown until the tree is there.
  assert.deepEqual(existingScope(null, plans), plans);
});

test("the path names the notebook and section", () => {
  assert.equal(scopePath(tree, plans), "Work / Plans");
  assert.equal(scopePath(tree, work), "Work");
  assert.equal(scopePath(tree, { mode: "all" }), null);
  assert.ok(sameScope(plans, { ...plans }));
  assert.ok(!sameScope(plans, work));
  assert.ok(!sameScope({ mode: "all" }, { mode: "recent" }));
});
