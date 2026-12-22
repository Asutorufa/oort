import { describe, it } from "node:test";
import assert from "node:assert/strict";
import type { Project, SessionSummary } from "../api/types";
import {
  applyProjectOrder,
  buildProjectGroups,
  buildRecentGroups,
  dayBounds,
  FIRST_PAGE,
  formatCompactAge,
  groupFilter,
  groupIdOf,
  isGroupCollapsed,
  isScheduledSession,
  loadCollapsedGroups,
  mergeSessions,
  mergeVisibleOrder,
  moreCount,
  NEXT_PAGE,
  reorderProjectIds,
  timeBucket,
} from "./sidebarModel.ts";

function makeSession(overrides: Partial<SessionSummary> & { id: string }): SessionSummary {
  return {
    title: overrides.id,
    title_source: "auto",
    provider: "openai",
    model: "gpt-4o",
    approval_policy: "on-request",
    lineage: {
      parent_session_id: null,
      parent_tool_call_id: null,
      depth: 0,
      workspace_root: null,
      builtin_groups: [],
    },
    status: "idle",
    turn: 1,
    message_count: 2,
    pinned: false,
    archived: false,
    created_at: 0,
    updated_at: 0,
    active: false,
    ...overrides,
  };
}

function makeProject(id: string, name: string): Project {
  return {
    id,
    name,
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
    roots: [],
  };
}

describe("formatCompactAge", () => {
  const now = Date.UTC(2026, 11, 8, 12, 0, 0);

  it("formats seconds, minutes, hours, days, weeks, months, and years", () => {
    assert.equal(formatCompactAge(now - 10_000, now), "now");
    assert.equal(formatCompactAge(now - 5 * 60_000, now), "5m");
    assert.equal(formatCompactAge(now - 3 * 3600_000, now), "3h");
    assert.equal(formatCompactAge(now - 4 * 86_400_000, now), "4d");
    assert.equal(formatCompactAge(now - 14 * 86_400_000, now), "2w");
    assert.equal(formatCompactAge(now - 65 * 86_400_000, now), "2mo");
    assert.equal(formatCompactAge(now - 400 * 86_400_000, now), "1y");
  });
});

describe("buildRecentGroups", () => {
  const now = new Date(2026, 11, 8, 15, 0, 0).getTime();
  const day = 86_400_000;

  it("groups Pinned, Today, Yesterday, Last 7 days, and Older and collapses older buckets by default", () => {
    const items = [
      makeSession({ id: "p1", pinned: true, updated_at: now - 5 * day }),
      makeSession({ id: "t1", updated_at: now - 3600_000 }),
      makeSession({ id: "y1", updated_at: now - day }),
      makeSession({ id: "w1", updated_at: now - 4 * day }),
      makeSession({ id: "o1", updated_at: now - 12 * day }),
    ];

    const groups = buildRecentGroups(items, "t1", { allowPinned: true, now });
    assert.deepEqual(
      groups.map((g) => [g.labelKey, g.items.length, g.defaultCollapsed]),
      [
        ["sidebar.pinned", 1, false],
        ["sidebar.today", 1, false],
        ["sidebar.yesterday", 1, false],
        ["sidebar.last7", 1, true],
        ["sidebar.older", 1, true],
      ],
    );
  });

  it("expands Last 7 days by default when the selected session is inside it", () => {
    const items = [makeSession({ id: "w1", updated_at: now - 4 * day })];
    const groups = buildRecentGroups(items, "w1", { allowPinned: true, now });
    assert.equal(groups[0].defaultCollapsed, false);
  });
});

describe("buildProjectGroups", () => {
  it("keeps the active project and Standalone expanded and collapses inactive projects by default", () => {
    const projects = [makeProject("p1", "Oort Core"), makeProject("p2", "Mobile Client")];
    const items = [
      makeSession({ id: "s1", lineage: { ...makeSession({ id: "x" }).lineage, project_id: "p1" } }),
      makeSession({ id: "s2", lineage: { ...makeSession({ id: "x" }).lineage, project_id: "p2" } }),
      makeSession({ id: "s3" }),
    ];

    const groups = buildProjectGroups(items, projects, "s2");
    assert.deepEqual(
      groups.map((g) => [g.id, g.hasActive, g.defaultCollapsed]),
      [
        ["project:p1", false, true],
        ["project:p2", true, false],
        ["project:__standalone__", false, false],
      ],
    );
  });
});

describe("isGroupCollapsed & loadCollapsedGroups", () => {
  it("honors explicit saved overrides over defaultCollapsed", () => {
    const saved = loadCollapsedGroups(JSON.stringify({ "recent:sidebar.last7": false, bad: "x" }));
    assert.deepEqual(saved, { "recent:sidebar.last7": false });
    assert.equal(isGroupCollapsed({ id: "recent:sidebar.last7", defaultCollapsed: true }, saved), false);
    assert.equal(isGroupCollapsed({ id: "recent:sidebar.older", defaultCollapsed: true }, saved), true);
  });
});

describe("isScheduledSession", () => {
  it("detects scheduled and cron sessions", () => {
    const base = makeSession({ id: "a" });
    assert.equal(isScheduledSession(base), false);
    assert.equal(isScheduledSession({ lineage: { ...base.lineage, kind: "scheduled" } }), true);
    assert.equal(isScheduledSession({ lineage: { ...base.lineage, trigger_mode: "cron" } }), true);
  });
});

describe("reorderProjectIds", () => {
  const all = ["a", "h1", "b", "c", "h2", "d"];
  const visible = ["a", "b", "c", "d"];

  it("moves a project before / after a target among visible projects", () => {
    assert.deepEqual(reorderProjectIds(all, visible, "d", "a", "before"), ["d", "h1", "a", "b", "h2", "c"]);
    assert.deepEqual(reorderProjectIds(all, visible, "a", "c", "after"), ["b", "h1", "c", "a", "h2", "d"]);
  });

  it("keeps hidden projects in their slots", () => {
    const next = reorderProjectIds(all, visible, "b", "d", "after")!;
    assert.equal(next[1], "h1");
    assert.equal(next[4], "h2");
    assert.deepEqual(next, ["a", "h1", "c", "d", "h2", "b"]);
  });

  it("returns null for no-op moves and unknown or hidden ids", () => {
    assert.equal(reorderProjectIds(all, visible, "a", "a", "before"), null);
    assert.equal(reorderProjectIds(all, visible, "a", "b", "before"), null);
    assert.equal(reorderProjectIds(all, visible, "b", "a", "after"), null);
    assert.equal(reorderProjectIds(all, visible, "h1", "a", "before"), null);
    assert.equal(reorderProjectIds(all, visible, "a", "zz", "after"), null);
  });
});

describe("applyProjectOrder", () => {
  it("sorts by the given ids and appends unlisted items in original order", () => {
    const items = ["a", "b", "c", "d"].map((id) => makeProject(id, id));
    assert.deepEqual(
      applyProjectOrder(items, ["c", "a"]).map((p) => p.id),
      ["c", "a", "b", "d"],
    );
  });

  it("keeps the Standalone group last after reordering projects", () => {
    const items = [makeProject("p1", "One"), makeProject("p2", "Two")];
    const sessions = [
      makeSession({ id: "s1", lineage: { ...makeSession({ id: "x" }).lineage, project_id: "p1" } }),
      makeSession({ id: "s2", lineage: { ...makeSession({ id: "x" }).lineage, project_id: "p2" } }),
      makeSession({ id: "s3" }),
    ];
    const groups = buildProjectGroups(sessions, applyProjectOrder(items, ["p2", "p1"]), null);
    assert.deepEqual(
      groups.map((g) => g.id),
      ["project:p2", "project:p1", "project:__standalone__"],
    );
  });
});

describe("mergeVisibleOrder", () => {
  it("permutes visible projects within their slots and leaves hidden ones in place", () => {
    assert.deepEqual(mergeVisibleOrder(["a", "h1", "b", "c", "h2"], ["c", "a", "b"]), ["c", "h1", "a", "b", "h2"]);
  });

  it("ignores unknown ids", () => {
    assert.deepEqual(mergeVisibleOrder(["a", "b"], ["zz", "b", "a"]), ["b", "a"]);
  });
});

describe("group paging", () => {
  const inProject = (id: string, project_id: string, over: Partial<SessionSummary> = {}) =>
    makeSession({ id, lineage: { ...makeSession({ id: "x" }).lineage, project_id }, ...over });

  it("counts sessions that are not loaded", () => {
    const projects = [makeProject("p1", "One")];
    const items = [inProject("a", "p1"), inProject("b", "p1"), makeSession({ id: "c" })];
    const totals = { "project:p1": 34, "project:__standalone__": 1 };
    const [p1, standalone] = buildProjectGroups(items, projects, null, totals);
    assert.deepEqual([p1.total, moreCount(p1)], [34, NEXT_PAGE]);
    assert.deepEqual([standalone.total, moreCount(standalone)], [1, 0]);
    assert.equal(moreCount({ items, total: 5 }), 2);
    // A count older than the list never hides or invents rows.
    assert.equal(buildProjectGroups(items, projects, null, {})[0].total, 2);
  });

  it("counts a project it does not know under Standalone, where its sessions show", () => {
    const groups = buildProjectGroups([inProject("a", "new"), makeSession({ id: "c" })], [], null, {
      "project:new": 9,
      "project:__standalone__": 2,
      "recent:sidebar.today": 50,
    });
    assert.deepEqual(groups.map((g) => [g.id, g.total]), [["project:__standalone__", 11]]);
  });

  it("shows an older open session in its group, after the first page", () => {
    const first = Array.from({ length: FIRST_PAGE }, (_, i) => inProject(`s${i}`, "p1", { updated_at: 100 + i }));
    const open = inProject("old", "p1", { updated_at: 1 });
    const [g] = buildProjectGroups(mergeSessions([open], first), [makeProject("p1", "One")], "old", { "project:p1": 30 });
    assert.equal(g.hasActive, true);
    assert.equal(g.items.at(-1)?.id, "old");
    assert.equal(moreCount(g), NEXT_PAGE);
    assert.equal(moreCount({ ...g, total: 12 }), 3);
  });

  it("merges pages without repeats, in list order", () => {
    const fresh = makeSession({ id: "b", title: "fresh", updated_at: 5 });
    const merged = mergeSessions(
      [fresh, makeSession({ id: "a", updated_at: 5 })],
      [makeSession({ id: "b", title: "stale", updated_at: 5 }), makeSession({ id: "pin", pinned: true, updated_at: 1 }), makeSession({ id: "n", updated_at: 9 })],
    );
    assert.deepEqual(merged.map((s) => s.id), ["pin", "n", "b", "a"]);
    assert.equal(merged[2].title, "fresh");
  });

  it("asks for exactly the sessions of each time group", () => {
    const now = new Date(2026, 11, 8, 15, 0, 0).getTime();
    const bounds = dayBounds(now);
    const hours = Array.from({ length: 24 * 9 }, (_, i) => now - i * 3600_000);
    for (const key of ["today", "yesterday", "last7", "older"]) {
      const id = groupIdOf("recent", key);
      const f = groupFilter(id, bounds)!;
      assert.equal(f.pinned, false);
      const asked = hours.filter((ms) => ms >= (f.updated_since ?? -Infinity) && ms < (f.updated_before ?? Infinity));
      assert.deepEqual(asked, hours.filter((ms) => `recent:${timeBucket(ms, now)}` === id));
      assert.ok(asked.length > 0);
    }
  });

  it("asks for a project or for sessions outside projects", () => {
    const bounds = dayBounds();
    assert.deepEqual(groupFilter(groupIdOf("project", "p1"), bounds), { pinned: false, project_id: "p1" });
    assert.deepEqual(groupFilter(groupIdOf("project", ""), bounds), { pinned: false, standalone: true });
    // Pinned sessions are always loaded: nothing more to ask for.
    assert.equal(groupFilter(groupIdOf("recent", "pinned"), bounds), null);
  });
});
