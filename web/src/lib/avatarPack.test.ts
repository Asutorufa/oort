import assert from "node:assert/strict";
import { test } from "node:test";
import { canHavePack, clipOf, packFileUrl, usesPack, type PackManifest } from "./avatarPack.ts";

const state = (media: string, mime: string) => ({ media, mime, loop: true, duration_ms: null, fallback: "anchor.png" });
const pack: PackManifest = {
  version: 1,
  anchor: "anchor.png",
  background: "transparent",
  theme_hint: null,
  states: { idle: state("idle.webp", "image/webp"), working: state("working.webm", "video/webm") },
};

test("a clip that is missing or broken falls back to idle, then to the still picture", () => {
  assert.deepEqual(clipOf(pack, "working"), { file: "working.webm", video: true, loop: true });
  assert.equal(clipOf(pack, "done")?.file, "idle.webp");
  assert.equal(clipOf(pack, "working", new Set(["working.webm"]))?.file, "idle.webp");
  assert.equal(clipOf(pack, "working", new Set(["working.webm", "idle.webp"])), null);
  assert.equal(clipOf({ ...pack, states: {} }, "idle"), null);
});

test("only the anchor of the bot itself is its pack", () => {
  assert.ok(usesPack("mia", "image", "/api/bots/mia/avatar/anchor?v=1"));
  assert.ok(usesPack("mia", "image", "/api/bots/mia/avatar/anchor"));
  assert.ok(!usesPack("mia", "image", "/api/bots/max/avatar/anchor?v=1"));
  assert.ok(!usesPack("mia", "emoji", "/api/bots/mia/avatar/anchor"));
  assert.ok(!usesPack("mia", "image", null));
});

test("addresses carry the version, and plugins' bots have no pack", () => {
  assert.equal(packFileUrl("mia", "idle.webp", "r1"), "/api/bots/mia/avatar/idle.webp?v=r1");
  assert.equal(packFileUrl("mia", "idle.webp", null), "/api/bots/mia/avatar/idle.webp");
  assert.ok(canHavePack("0199-ab") && canHavePack("oort"));
  assert.ok(!canHavePack("plugin:rust:helper"));
});
