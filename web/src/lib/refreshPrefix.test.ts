import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { refreshSummary } from "./refreshPrefix.ts";

const t = (key: string, params?: Record<string, string | number>) => (params ? `${key}:${JSON.stringify(params)}` : key);
const none = { changed: false, prompt_changed: false, added_tools: [], removed_tools: [], updated_tools: [], prompt_kept: false };

describe("refreshSummary", () => {
  it("says when nothing changed", () => {
    assert.equal(refreshSummary(t, none), "refresh.none");
  });

  it("lists added and removed tools and a new prompt", () => {
    const s = refreshSummary(t, { ...none, changed: true, prompt_changed: true, added_tools: ["a", "b"], removed_tools: ["c"] });
    assert.equal(s, `refresh.done:${JSON.stringify({ summary: 'refresh.added:{"n":2}, refresh.removed:{"n":1}, refresh.prompt' })}`);
  });
});
