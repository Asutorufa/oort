import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { mediaItems, mediaLayout, safeImage, safeLink } from "./mediaCards.ts";

describe("media_cards data", () => {
  it("keeps real addresses and drops the rest", () => {
    assert.equal(safeImage("https://img.dev/a.jpg"), "https://img.dev/a.jpg");
    assert.equal(safeImage("/api/attachments/abc"), "/api/attachments/abc");
    assert.equal(safeImage("javascript:alert(1)"), undefined);
    assert.equal(safeImage("data:image/png;base64,AA"), undefined);
    assert.equal(safeImage("/api/attachments/../x"), undefined);
    assert.equal(safeImage("//evil.dev/a.jpg"), undefined);
    assert.equal(safeLink("http://a.dev/x"), "http://a.dev/x");
    assert.equal(safeLink("/api/attachments/a"), undefined);
  });

  it("reads items while they stream in", () => {
    const items = mediaItems([{ title: "Kyoto", image_url: "javascript:x", url: "https://k.dev", badge: " " }, { description: "no title yet" }, "junk"]);
    assert.deepEqual(items, [{ title: "Kyoto", subtitle: undefined, description: undefined, image: undefined, url: "https://k.dev", badge: undefined }]);
    assert.deepEqual(mediaItems(undefined), []);
    assert.equal(mediaLayout("grid"), "grid");
    assert.equal(mediaLayout("masonry"), "list");
  });
});
