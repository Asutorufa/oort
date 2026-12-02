import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { availableCanvasPresets, clampCanvasWidthPct, viewportTier } from "./viewport.ts";

describe("viewportTier", () => {
  it("classifies phone, tablet, and desktop widths at exact boundaries", () => {
    assert.equal(viewportTier(360), "phone");
    assert.equal(viewportTier(767), "phone");
    assert.equal(viewportTier(768), "tablet");
    assert.equal(viewportTier(1024), "tablet");
    assert.equal(viewportTier(1100), "tablet");
    assert.equal(viewportTier(1101), "desktop");
    assert.equal(viewportTier(1440), "desktop");
  });
});

describe("clampCanvasWidthPct", () => {
  it("enforces 300px minimum width on both panes on tablet widths", () => {
    // 712px container (768px tablet minus 56px rail): 300/712 = 42.1%, (712-300)/712 = 57.9%
    assert.equal(clampCanvasWidthPct(712, 20), 42.1);
    assert.equal(clampCanvasWidthPct(712, 80), 57.9);
    assert.equal(clampCanvasWidthPct(712, 50), 50);
  });

  it("respects 30%–72% bounds on wide desktop viewports", () => {
    assert.equal(clampCanvasWidthPct(1400, 10), 30);
    assert.equal(clampCanvasWidthPct(1400, 90), 72);
    assert.equal(clampCanvasWidthPct(1400, 52.4), 52.4);
  });
});

describe("availableCanvasPresets", () => {
  it("hides all viewport presets on phones", () => {
    assert.deepEqual(availableCanvasPresets("phone", 390), {
      showPresets: false,
      showTabletPreset: false,
      showMobilePreset: false,
    });
  });

  it("filters presets wider than the current pane on tablets", () => {
    assert.deepEqual(availableCanvasPresets("tablet", 460), {
      showPresets: true,
      showTabletPreset: false,
      showMobilePreset: true,
    });
    assert.deepEqual(availableCanvasPresets("tablet", 820), {
      showPresets: true,
      showTabletPreset: true,
      showMobilePreset: true,
    });
  });

  it("shows all presets on desktop", () => {
    assert.deepEqual(availableCanvasPresets("desktop", 600), {
      showPresets: true,
      showTabletPreset: true,
      showMobilePreset: true,
    });
  });
});
