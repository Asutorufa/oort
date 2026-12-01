import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { asWidget, supersededWidgetCallIds } from "./protocol.ts";

describe("widget protocol in-place replacement", () => {
  it("parses optional widget id slug in asWidget", () => {
    const spec = asWidget({ widget_type: "inline_html", id: " breakout ", title: "Game", data: { html: "<div/>" } });
    assert.equal(spec?.id, "breakout");
    assert.equal(spec?.title, "Game");
  });

  it("marks earlier widget calls with the same id as superseded, ignoring failed replacements", () => {
    const superseded = supersededWidgetCallIds([
      { callId: "c1", spec: asWidget({ widget_type: "inline_html", id: "game", data: { html: "v1" } }) },
      { callId: "c2", spec: asWidget({ widget_type: "inline_html", id: "game", data: { html: "bad" } }), failed: true },
      { callId: "c3", spec: asWidget({ widget_type: "inline_html", id: "other", data: { html: "x" } }) },
      { callId: "c4", spec: asWidget({ widget_type: "inline_html", id: "game", data: { html: "v2" } }) },
    ]);
    assert.ok(superseded.has("c1"));
    assert.ok(!superseded.has("c2"));
    assert.ok(!superseded.has("c3"));
    assert.ok(!superseded.has("c4"));
  });
});
