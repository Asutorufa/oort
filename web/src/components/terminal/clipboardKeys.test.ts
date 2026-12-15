import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { clipboardKeyAction, type KeyLike } from "./clipboardKeys.ts";

const key = (k: string, mods: Partial<KeyLike> = {}): KeyLike => ({
  type: "keydown",
  key: k,
  code: `Key${k.toUpperCase()}`,
  ctrlKey: true,
  shiftKey: false,
  altKey: false,
  metaKey: false,
  ...mods,
});

describe("clipboardKeyAction", () => {
  it("copies on Ctrl+C only with a selection, else sends ^C", () => {
    assert.equal(clipboardKeyAction(key("c"), false, true), "copy");
    assert.equal(clipboardKeyAction(key("c"), false, false), null);
  });

  it("never sends ^C on Ctrl+Shift+C", () => {
    assert.equal(clipboardKeyAction(key("C", { shiftKey: true }), false, true), "copy");
    assert.equal(clipboardKeyAction(key("C", { shiftKey: true }), false, false), "swallow");
  });

  it("pastes on Ctrl+V and Ctrl+Shift+V", () => {
    assert.equal(clipboardKeyAction(key("v"), false, false), "paste-native");
    assert.equal(clipboardKeyAction(key("V", { shiftKey: true }), false, false), "paste-read");
  });

  it("uses the physical key, so non-Latin layouts work", () => {
    assert.equal(clipboardKeyAction({ ...key("м"), code: "KeyV" }, false, false), "paste-native");
  });

  it("leaves macOS, Alt/Meta combos, other keys and keyup alone", () => {
    assert.equal(clipboardKeyAction(key("v"), true, false), null);
    assert.equal(clipboardKeyAction(key("c"), true, true), null);
    assert.equal(clipboardKeyAction(key("v", { altKey: true }), false, false), null);
    assert.equal(clipboardKeyAction(key("c", { metaKey: true }), false, true), null);
    assert.equal(clipboardKeyAction(key("d"), false, true), null);
    assert.equal(clipboardKeyAction(key("v", { type: "keyup" }), false, false), null);
    assert.equal(clipboardKeyAction(key("v", { ctrlKey: false }), false, false), null);
  });
});
