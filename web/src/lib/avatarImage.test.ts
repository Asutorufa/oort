import assert from "node:assert/strict";
import test from "node:test";
import { acceptedImageRef, cropSquare, firstGrapheme, MAX_AVATAR_REF } from "./avatarImage.ts";

test("crops the centred square and caps it at 256 px", () => {
  assert.deepEqual(cropSquare(1000, 500), { sx: 250, sy: 0, side: 500, out: 256 });
  assert.deepEqual(cropSquare(120, 300), { sx: 0, sy: 90, side: 120, out: 120 });
  assert.deepEqual(cropSquare(64, 64), { sx: 0, sy: 0, side: 64, out: 64 });
});

test("accepts the refs the server accepts", () => {
  assert.ok(acceptedImageRef("https://example.com/a.png"));
  assert.ok(acceptedImageRef("/api/stickers/a.png"));
  assert.ok(acceptedImageRef("data:image/webp;base64,UklGRg=="));
  for (const bad of ["data:image/svg+xml;base64,PHN2Zz4=", "javascript:alert(1)", "https://x.test/a b.png", "a.png", "data:image/png;base64,", `data:image/png;base64,${"A".repeat(MAX_AVATAR_REF)}`]) {
    assert.ok(!acceptedImageRef(bad), bad);
  }
});

test("takes one emoji as a person sees it", () => {
  assert.equal(firstGrapheme("  🌿 leaf"), "🌿");
  assert.equal(firstGrapheme("👩‍👩‍👧x"), "👩‍👩‍👧");
  assert.equal(firstGrapheme("🇯🇵"), "🇯🇵");
  assert.equal(firstGrapheme(""), "");
});
