import type { Project, SessionPageQuery, SessionSummary } from "../api/types";

export type RecentBucket =
  | "sidebar.pinned"
  | "sidebar.today"
  | "sidebar.yesterday"
  | "sidebar.last7"
  | "sidebar.older";

export interface SidebarGroup<T extends SessionSummary = SessionSummary> {
  id: string;
  kind: "recent" | "project" | "standalone";
  labelKey?: RecentBucket | "projects.sidebarStandalone";
  project?: Project;
  /** The loaded sessions. */
  items: T[];
  /** All sessions of the group, loaded or not. */
  total: number;
  hasActive: boolean;
  defaultCollapsed: boolean;
}

export const COLLAPSED_GROUPS_KEY = "oort.sidebar.collapsedGroups";

/** Where today, yesterday and the last 7 days start (ms), by the local calendar. */
export interface DayBounds {
  today: number;
  yesterday: number;
  last7: number;
}

export function dayBounds(now = Date.now()): DayBounds {
  const d = new Date(now);
  const start = (daysAgo: number) => new Date(d.getFullYear(), d.getMonth(), d.getDate() - daysAgo).getTime();
  return { today: start(0), yesterday: start(1), last7: start(6) };
}

/** Classifies a timestamp (ms) into Today / Yesterday / Last 7 days / Older using local calendar days. */
export function timeBucket(ms: number, now = Date.now()): Exclude<RecentBucket, "sidebar.pinned"> {
  const bounds = dayBounds(now);
  if (ms >= bounds.today) return "sidebar.today";
  if (ms >= bounds.yesterday) return "sidebar.yesterday";
  if (ms >= bounds.last7) return "sidebar.last7";
  return "sidebar.older";
}

/** Full size of each group by group id, as the server counted them. */
export type GroupTotals = Record<string, number>;

const STANDALONE_ID = "project:__standalone__";

/** The sidebar's id for a group key of `GET /sessions/groups`. */
export const groupIdOf = (by: "project" | "recent", key: string) =>
  by === "recent" ? `recent:sidebar.${key}` : key ? `project:${key}` : STANDALONE_ID;

/** Selects a group's unpinned sessions in `GET /sessions` (pinned ones are always loaded). */
export function groupFilter(groupId: string, bounds: DayBounds): SessionPageQuery | null {
  if (groupId === STANDALONE_ID) return { pinned: false, standalone: true };
  if (groupId.startsWith("project:")) return { pinned: false, project_id: groupId.slice("project:".length) };
  switch (groupId) {
    case "recent:sidebar.today":
      return { pinned: false, updated_since: bounds.today };
    case "recent:sidebar.yesterday":
      return { pinned: false, updated_since: bounds.yesterday, updated_before: bounds.today };
    case "recent:sidebar.last7":
      return { pinned: false, updated_since: bounds.last7, updated_before: bounds.yesterday };
    case "recent:sidebar.older":
      return { pinned: false, updated_before: bounds.last7 };
    default:
      return null;
  }
}

/** Joins overlapping lists into one, in list order: pinned first, then newest, then id. Earlier lists win. */
export function mergeSessions<T extends SessionSummary>(...lists: T[][]): T[] {
  const byId = new Map<string, T>();
  for (const list of lists) for (const s of list) if (!byId.has(s.id)) byId.set(s.id, s);
  return [...byId.values()].sort(
    (a, b) => Number(b.pinned) - Number(a.pinned) || b.updated_at - a.updated_at || (a.id < b.id ? 1 : -1),
  );
}

/** Unpinned sessions a group starts with, and how many each "Show more" adds. */
export const FIRST_PAGE = 8;
export const NEXT_PAGE = 20;

/** How many sessions the group's "Show more" would add (0: everything is loaded). */
export const moreCount = (g: Pick<SidebarGroup, "items" | "total">) =>
  Math.min(NEXT_PAGE, Math.max(0, g.total - g.items.length));

/** Compact monospace age string for sidebar rows (e.g. `now`, `5m`, `1h`, `1d`, `4d`, `2w`). */
export function formatCompactAge(ms: number, now = Date.now()): string {
  const diffSec = Math.max(0, Math.floor((now - ms) / 1000));
  if (diffSec < 60) return "now";
  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return `${mins}m`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h`;
  const days = Math.floor(hours / 24);
  if (days < 7) return `${days}d`;
  if (days < 30) return `${Math.floor(days / 7)}w`;
  if (days < 365) return `${Math.floor(days / 30)}mo`;
  return `${Math.floor(days / 365)}y`;
}

/** Returns true when the session represents a scheduled / cron task. */
export function isScheduledSession(s: Pick<SessionSummary, "lineage">): boolean {
  const kind = s.lineage?.kind?.toLowerCase();
  const trigger = s.lineage?.trigger_mode?.toLowerCase();
  return kind === "scheduled" || kind === "cron" || trigger === "schedule" || trigger === "cron";
}

const RECENT_ORDER: RecentBucket[] = [
  "sidebar.pinned",
  "sidebar.today",
  "sidebar.yesterday",
  "sidebar.last7",
  "sidebar.older",
];

/** Builds collapsible groups for the Recent (or Archive) view. */
export function buildRecentGroups<T extends SessionSummary>(
  items: T[],
  selected: string | null,
  opts: { allowPinned: boolean; now?: number; totals?: GroupTotals },
): SidebarGroup<T>[] {
  const buckets = new Map<RecentBucket, T[]>();
  for (const s of items) {
    const key: RecentBucket = opts.allowPinned && s.pinned ? "sidebar.pinned" : timeBucket(s.updated_at, opts.now);
    const list = buckets.get(key);
    if (list) list.push(s);
    else buckets.set(key, [s]);
  }
  const groups: SidebarGroup<T>[] = [];
  for (const key of RECENT_ORDER) {
    const list = buckets.get(key);
    if (!list || list.length === 0) continue;
    const hasActive = selected != null && list.some((s) => s.id === selected);
    const isOlderBucket = key === "sidebar.last7" || key === "sidebar.older";
    const id = `recent:${key}`;
    groups.push({
      id,
      kind: "recent",
      labelKey: key,
      items: list,
      total: Math.max(list.length, opts.totals?.[id] ?? 0),
      hasActive,
      defaultCollapsed: isOlderBucket && !hasActive,
    });
  }
  return groups;
}

/** Builds collapsible groups for the By Project view. */
export function buildProjectGroups<T extends SessionSummary>(
  items: T[],
  projectItems: Project[],
  selected: string | null,
  totals: GroupTotals = {},
): SidebarGroup<T>[] {
  const projectIds = new Set(projectItems.map((p) => p.id));
  const projectGroups: SidebarGroup<T>[] = [];
  let anyProjectActive = false;

  for (const proj of projectItems) {
    const list = items.filter((s) => s.lineage.project_id === proj.id);
    if (list.length === 0) continue;
    const hasActive = selected != null && list.some((s) => s.id === selected);
    if (hasActive) anyProjectActive = true;
    projectGroups.push({
      id: `project:${proj.id}`,
      kind: "project",
      project: proj,
      items: list,
      total: Math.max(list.length, totals[`project:${proj.id}`] ?? 0),
      hasActive,
      defaultCollapsed: false,
    });
  }

  for (let i = 0; i < projectGroups.length; i++) {
    const g = projectGroups[i];
    g.defaultCollapsed = anyProjectActive ? !g.hasActive : i > 0;
  }

  const standalone = items.filter((s) => !s.lineage.project_id || !projectIds.has(s.lineage.project_id));
  if (standalone.length > 0) {
    const hasActive = selected != null && standalone.some((s) => s.id === selected);
    // Sessions of a project this list does not know (yet) show here, so they count here.
    const known = new Set([...projectIds].map((id) => `project:${id}`));
    const total = Object.entries(totals).reduce(
      (sum, [id, n]) => (id.startsWith("project:") && !known.has(id) ? sum + n : sum),
      0,
    );
    projectGroups.push({
      id: STANDALONE_ID,
      kind: "standalone",
      labelKey: "projects.sidebarStandalone",
      items: standalone,
      total: Math.max(standalone.length, total),
      hasActive,
      defaultCollapsed: false,
    });
  }

  return projectGroups;
}

export type DropPosition = "before" | "after";

/**
 * Computes the full persisted project order after dragging `draggedId` before/after `targetId`
 * among the visible projects. Hidden projects (not in `visibleIds`) keep their slots, so only the
 * visible projects are permuted among the positions they already occupy. Returns `null` when the
 * move is a no-op or refers to unknown / hidden ids.
 */
export function reorderProjectIds(
  allIds: string[],
  visibleIds: string[],
  draggedId: string,
  targetId: string,
  position: DropPosition,
): string[] | null {
  if (draggedId === targetId) return null;
  const visibleInOrder = allIds.filter((id) => visibleIds.includes(id));
  if (!visibleInOrder.includes(draggedId) || !visibleInOrder.includes(targetId)) return null;

  const moved = visibleInOrder.filter((id) => id !== draggedId);
  const at = moved.indexOf(targetId) + (position === "after" ? 1 : 0);
  moved.splice(at, 0, draggedId);
  if (moved.every((id, i) => id === visibleInOrder[i])) return null;

  return mergeVisibleOrder(allIds, moved);
}

/**
 * Writes a new order of the visible projects back into the full order: visible projects fill the
 * slots visible projects held before, hidden ones stay where they were. Ids in `visibleOrder` that
 * are not in `allIds` are ignored; visible slots left over keep their previous id.
 */
export function mergeVisibleOrder(allIds: string[], visibleOrder: string[]): string[] {
  const known = new Set(allIds);
  const visible = visibleOrder.filter((id) => known.has(id));
  const visibleSet = new Set(visible);
  let next = 0;
  return allIds.map((id) => (visibleSet.has(id) ? visible[next++] : id));
}

/** Reorders `items` to follow `ids`; items not listed keep their relative order at the end. */
export function applyProjectOrder<T extends { id: string }>(items: T[], ids: string[]): T[] {
  const rank = new Map(ids.map((id, i) => [id, i]));
  return items
    .map((item, i) => ({ item, i, r: rank.get(item.id) ?? ids.length + i }))
    .sort((a, b) => a.r - b.r)
    .map((x) => x.item);
}

/** Resolves whether a group is currently collapsed, honoring saved overrides first. */
export function isGroupCollapsed(
  group: Pick<SidebarGroup, "id" | "defaultCollapsed">,
  saved: Record<string, boolean>,
): boolean {
  return Object.prototype.hasOwnProperty.call(saved, group.id) ? saved[group.id] : group.defaultCollapsed;
}

/** Safely parses persisted group collapse overrides from localStorage. */
export function loadCollapsedGroups(raw: string | null): Record<string, boolean> {
  if (!raw) return {};
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const out: Record<string, boolean> = {};
    for (const [k, v] of Object.entries(parsed as Record<string, unknown>)) {
      if (typeof v === "boolean") out[k] = v;
    }
    return out;
  } catch {
    return {};
  }
}
