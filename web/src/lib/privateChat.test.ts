import assert from "node:assert/strict";
import { test } from "node:test";
import { activePrivateChat, closePrivateChat, isPrivateDraft, isPrivateSession, NEW_PRIVATE_DRAFT, openPrivateChat } from "./privateChat.ts";

test("private chats are known by their id", () => {
  assert.equal(isPrivateSession("private_0198"), true);
  assert.equal(isPrivateSession("0198"), false);
  assert.equal(isPrivateSession(null), false);
  assert.equal(isPrivateDraft(NEW_PRIVATE_DRAFT), true);
  assert.equal(isPrivateDraft("private_0198"), true);
  assert.equal(isPrivateDraft("new"), false);
});

test("only the chat being shown is closed", () => {
  openPrivateChat("private_a");
  // Editing a message moved on to another branch before the old one reported its end.
  openPrivateChat("private_b");
  assert.equal(closePrivateChat("private_a"), false);
  assert.equal(activePrivateChat(), "private_b");
  assert.equal(closePrivateChat("private_b"), true);
  assert.equal(activePrivateChat(), null);
});
