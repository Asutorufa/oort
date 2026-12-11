import type { Project, SessionSummary } from "../api/types";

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
  items: T[];
  hasActive: boolean;
  defaultCollapsed: boolean;
}

export const COLLAPSED_GROUPS_KEY = "oort.sidebar.collapsedGroups";

/** Classifies a timestamp (ms) into Today / Yesterday / Last 7 days / Older using local calendar days. */
export function timeBucket(ms: number, now = Date.now()): Exclude<RecentBucket, "sidebar.pinned"> {
  const d = new Date(ms);
  const today = new Date(now);
  const days = Math.floor(
    (new Date(today.toDateString()).getTime() - new Date(d.toDateString()).getTime()) / 86_400_000,
  );
  if (days <= 0) return "sidebar.today";
  if (days === 1) return "sidebar.yesterday";
  if (days < 7) return "sidebar.last7";
  return "sidebar.older";
}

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
  opts: { allowPinned: boolean; now?: number },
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
    groups.push({
      id: `recent:${key}`,
      kind: "recent",
      labelKey: key,
      items: list,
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
    projectGroups.push({
      id: "project:__standalone__",
      kind: "standalone",
      labelKey: "projects.sidebarStandalone",
      items: standalone,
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
