import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { asWidget, supersededWidgetCallIds } from "./protocol.ts";
import { effectiveUiCall } from "../lib/toolCall.ts";
import type { ToolCall, ToolResult } from "../api/types";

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

describe("canonical widget calls from ACP agents", () => {
  const wrapped: ToolCall = {
    id: "acp1_w",
    name: "render_widget",
    arguments: { server: "oort", tool: "render_widget", arguments: { widget_type: "inline_html", id: "w", data: { html: "<b/>" } } },
  };

  it("prefers the result's ui_call over the agent's wrapped arguments", () => {
    assert.equal(asWidget(wrapped.arguments), null);
    const result: ToolResult = {
      tool_call_id: "acp1_w",
      content: "Displayed inline_html widget oort_mcp_x",
      is_error: false,
      ui_call: { name: "render_widget", arguments: { widget_type: "inline_html", id: "w", data: { html: "<b/>" } } },
    };
    const ui = effectiveUiCall(wrapped, result);
    assert.equal(ui.name, "render_widget");
    assert.equal(asWidget(ui.arguments)?.id, "w");
  });

  it("falls back to the call without a ui_call", () => {
    const native: ToolCall = { id: "c1", name: "render_widget", arguments: { widget_type: "quiz", data: {} } };
    assert.deepEqual(effectiveUiCall(native, undefined), { name: "render_widget", arguments: native.arguments });
    const plain: ToolResult = { tool_call_id: "c1", content: "ok", is_error: false };
    assert.equal(asWidget(effectiveUiCall(native, plain).arguments)?.widget_type, "quiz");
  });
});
