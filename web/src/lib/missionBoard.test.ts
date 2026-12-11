import { describe, it } from "node:test";
import assert from "node:assert/strict";
import type { MissionSessionCard } from "../api/missionControl.ts";
import {
  applyBoardEvent,
  batchItems,
  boardProjects,
  EMPTY_BOARD,
  filterCards,
  formatCost,
  formatElapsed,
  goalPercent,
  groupByStatus,
  needsDrawer,
  readableSummary,
  boardKpis,
} from "./missionBoard.ts";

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

const counts = { needs_approval: 0, running: 0, idle: 1, halted: 0, worktree_files: 0, spend_usd: 0, batch_eligible: 0, has_more_idle: false };

describe("applyBoardEvent", () => {
  it("replaces the board on a snapshot and applies deltas", () => {
    let s = applyBoardEvent(EMPTY_BOARD, { kind: "snapshot", cards: [card({ session_id: "a" })], account_quotas: [], counts, generated_at: 1 });
    assert.deepEqual(Object.keys(s.cards), ["a"]);
    s = applyBoardEvent(s, { kind: "card_upsert", card: card({ session_id: "b", status: "running" }) });
    assert.equal(s.cards.b.status, "running");
    s = applyBoardEvent(s, { kind: "card_removed", session_id: "a" });
    assert.deepEqual(Object.keys(s.cards), ["b"]);
    const same = applyBoardEvent(s, { kind: "card_removed", session_id: "zzz" });
    assert.equal(same, s);
    s = applyBoardEvent(s, { kind: "counts_updated", counts: { ...counts, running: 1 } });
    assert.equal(s.counts?.running, 1);
  });
});

describe("filters and grouping", () => {
  const cards = [
    card({ session_id: "a", title: "Auth refactor", project_id: "p1", protocol: "codex_app_server", status: "running", updated_at: 1 }),
    card({ session_id: "b", title: "Docs", project_id: "p2", workspace: { kind: "worktree", label: "feat/docs", branch: "feat/docs" }, updated_at: 3 }),
    card({ session_id: "c", title: "Pinned", pinned: true, updated_at: 0 }),
  ];
  it("filters by project, protocol and text", () => {
    assert.deepEqual(filterCards(cards, { project: "p1", protocol: "all", query: "" }).map((c) => c.session_id), ["a"]);
    assert.deepEqual(filterCards(cards, { project: null, protocol: "codex_app_server", query: "" }).map((c) => c.session_id), ["a"]);
    assert.deepEqual(filterCards(cards, { project: null, protocol: "all", query: "feat/DOCS" }).map((c) => c.session_id), ["b"]);
  });
  it("groups by column with pinned and recent first", () => {
    const g = groupByStatus(cards);
    assert.deepEqual(g.idle.map((c) => c.session_id), ["c", "b"]);
    assert.deepEqual(g.running.map((c) => c.session_id), ["a"]);
  });
  it("keeps the user's project order", () => {
    const order = [
      { id: "p2", name: "two" },
      { id: "p3", name: "three" },
      { id: "p1", name: "one" },
    ];
    assert.deepEqual(boardProjects(cards, order).map((p) => p.id), ["p2", "p1"]);
  });
});

describe("requests", () => {
  const req = { tool_name: "run_command", summary: "", reason: "", kind: "approval" as const, is_secret: false };
  it("batches only server-eligible requests", () => {
    const c = card({
      session_id: "a",
      pending_requests: [
        { ...req, request_id: "1", batch_eligible: true },
        { ...req, request_id: "2", batch_eligible: false },
      ],
    });
    assert.deepEqual(batchItems([c]), [{ session_id: "a", request_id: "1" }]);
  });
  it("sends answers and secrets to the drawer", () => {
    assert.equal(needsDrawer(card({ session_id: "a", pending_requests: [{ ...req, request_id: "1", batch_eligible: false }] })), false);
    assert.equal(needsDrawer(card({ session_id: "a", pending_requests: [{ ...req, kind: "elicitation", request_id: "1", batch_eligible: false }] })), true);
    assert.equal(needsDrawer(card({ session_id: "a", pending_requests: [{ ...req, is_secret: true, request_id: "1", batch_eligible: false }] })), true);
  });
});

describe("formatting", () => {
  it("parses goal progress", () => {
    assert.equal(goalPercent("68%"), 68);
    assert.equal(goalPercent("Turn 3/5"), 60);
    assert.equal(goalPercent("0.5"), 50);
    assert.equal(goalPercent("writing tests"), null);
    assert.equal(goalPercent(undefined), null);
  });
  it("formats elapsed time and cost", () => {
    assert.equal(formatElapsed(48), "00:48");
    assert.equal(formatElapsed(252), "04:12");
    assert.equal(formatElapsed(3900), "1:05:00");
    assert.equal(formatElapsed(268 * 3600 + 245), "11d 4h");
    assert.equal(formatCost(0.618), "$0.62");
    assert.equal(formatCost(0.001), "<$0.01");
    assert.equal(formatCost(0), null);
  });
});

it("tool summaries never show raw JSON objects", () => {
  assert.equal(readableSummary('{"text":"run_command"}'), "text: run_command");
  assert.equal(readableSummary('{"files":["a","b"],"n":2}'), "files: a, b · n: 2");
  assert.equal(readableSummary("cargo test -p x"), "cargo test -p x");
  assert.equal(readableSummary("{not json"), "{not json");
});

it("KPIs for the cards on screen", () => {
  const k = boardKpis([
    card({ session_id: "a", status: "running", metrics: { cost_usd: 0.5 }, diff_summary: { files: 2, additions: 1, deletions: 0 } }),
    card({ session_id: "b", metrics: { cost_usd: 0.25 } }),
  ]);
  assert.deepEqual(k, { running: 1, worktree_files: 2, spend_usd: 0.75 });
});
