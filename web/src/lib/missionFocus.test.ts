import { describe, it } from "node:test";
import assert from "node:assert/strict";
import type { MissionSessionCard, PendingRequest } from "../api/missionControl.ts";
import { diffExcerpt, formatAge, HALTED_FRESH_MS, inScope, isCasual, moveCursor, pendingApprovals, placeOf, requestView, splitZones } from "./missionFocus.ts";

function card(o: Partial<MissionSessionCard> & { session_id: string }): MissionSessionCard {
  return {
    title: o.session_id,
    status: "idle",
    protocol: "native",
    model: "m",
    approval_policy: "auto_readonly",
    pinned: false,
    pending_requests: [],
    queued_steers: 0,
    subagents: { total: 0, running: 0, items: [] },
    metrics: {},
    created_at: 0,
    updated_at: 0,
    ...o,
  };
}
const req = (o: Partial<PendingRequest>): PendingRequest => ({
  request_id: "r", kind: "approval", tool_name: "t", summary: "", reason: "", batch_eligible: false, is_secret: false, ...o,
});

describe("mission focus layout", () => {
  it("puts waiting, freshly halted and running sessions above, in that order", () => {
    const now = HALTED_FRESH_MS * 10;
    const z = splitZones(
      [
        card({ session_id: "idle", updated_at: now }),
        card({ session_id: "run", status: "running", updated_at: now }),
        card({ session_id: "old-halt", status: "halted", updated_at: 1 }),
        card({ session_id: "halt", status: "halted", updated_at: now - 1000 }),
        card({ session_id: "ask", status: "needs_approval", updated_at: 1 }),
      ],
      now,
    );
    assert.deepEqual(z.active.map((c) => c.session_id), ["ask", "halt", "run"]);
    assert.deepEqual(z.standby.map((c) => c.session_id), ["idle", "old-halt"]);
  });

  it("counts real approvals, not questions or secrets", () => {
    const c = card({
      session_id: "a",
      status: "needs_approval",
      pending_requests: [req({ request_id: "1" }), req({ request_id: "2", kind: "elicitation" }), req({ request_id: "3", is_secret: true })],
    });
    assert.deepEqual(pendingApprovals([c]), [{ session_id: "a", request_id: "1" }]);
  });

  it("calls only greetings and tests without work casual", () => {
    for (const title of ["hello", "こんにちは！", "Test 1", "テスト", "hello world", "안녕하세요"]) assert.ok(isCasual(card({ session_id: "x", title })), title);
    for (const title of ["Test the rate limiter", "history", "テスト計画の作成", "", "testing framework audit"]) assert.ok(!isCasual(card({ session_id: "x", title })), title);
    assert.ok(!isCasual(card({ session_id: "x", title: "test", pinned: true })));
    assert.ok(!isCasual(card({ session_id: "x", title: "test", workspace: { kind: "worktree", label: "b", branch: "b" } })));
    assert.ok(!isCasual(card({ session_id: "x", title: "test", diff_summary: { files: 1, additions: 1, deletions: 0 } })));
    assert.ok(inScope(card({ session_id: "x", title: "hi" }), "casual"));
    assert.ok(!inScope(card({ session_id: "x", title: "hi" }), "work"));
  });

  it("leaves out what is unknown about the place", () => {
    assert.equal(placeOf(card({ session_id: "a" })), null);
    assert.deepEqual(placeOf(card({ session_id: "a" }), "oort"), { project: "oort", place: undefined });
    assert.deepEqual(placeOf(card({ session_id: "a", workspace: { kind: "local", label: "oort" } })), { project: "oort", place: "local" });
    assert.deepEqual(placeOf(card({ session_id: "a", workspace: { kind: "worktree", label: "f", branch: "f" } }), "oort"), { project: "oort", place: "f" });
  });

  it("formats ages, moves the cursor and excerpts diffs", () => {
    assert.equal(formatAge(18 * 60000), "18m");
    assert.equal(formatAge(5 * 3600000), "5h");
    assert.equal(formatAge(50 * 3600000), "2d");
    assert.equal(moveCursor(["a", "b"], null, 1), "a");
    assert.equal(moveCursor(["a", "b"], "b", 1), "b");
    assert.equal(moveCursor(["a", "b"], "b", -1), "a");
    assert.equal(moveCursor([], null, 1), null);
    assert.deepEqual(diffExcerpt("--- a\n+++ b\n@@ -1 +1 @@\n x\n y\n-old\n+new\n z\n", 3).map((l) => l.text), [" y", "-old", "+new"]);
  });

  it("reads the diff of an approval widget from its arguments", () => {
    const diff = "--- a/deploy/w.yaml (revision 41)\n+++ b/deploy/w.yaml (revision 42)\n@@ -1 +1 @@\n-a\n+b";
    const call = (args: unknown) => ({ call: { id: "c", name: "render_widget", arguments: args } }) as Parameters<typeof requestView>[0];
    assert.deepEqual(requestView(call({ widget_type: "approval_diff", title: "Roll out", data: { summary: "Bump", diff } })), {
      title: "Roll out",
      note: "Bump",
      path: "deploy/w.yaml",
      diff,
    });
    assert.equal(requestView(call({ widget_type: "approval_diff", data: { diff, files: ["x", "y"] } }))?.path, "x, y");
    assert.equal(requestView(call({ widget_type: "quiz", data: {} })), null);
    assert.equal(requestView(undefined), null);
  });
});
