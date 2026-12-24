import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { sessions } from "../api";
import type { SessionSummary } from "../api/types";
import {
  dayBounds,
  FIRST_PAGE,
  groupFilter,
  groupIdOf,
  mergeSessions,
  NEXT_PAGE,
  type GroupTotals,
} from "../layout/sidebarModel";
import { useResource } from "./useResource";

export type GroupMode = "project" | "recent";

const GROUP_MODE_KEY = "oort.sidebar.groupMode";
const POLL_MS = 3000;
/** How long opening the archive waits for its chats, so that they come in with it. */
const ARCHIVE_WAIT_MS = 400;
/** The server's page limit. */
const MAX_PAGE = 200;

interface Slice {
  items: SessionSummary[];
  totals: GroupTotals;
  archivedTotal: number;
  /** Groups loaded beyond their first page. */
  expanded: string[];
}

/** The first `count` unpinned sessions of a group. */
async function loadGroup(groupId: string, archived: boolean, count: number, bounds: ReturnType<typeof dayBounds>) {
  const filter = groupFilter(groupId, bounds);
  const items: SessionSummary[] = [];
  let cursor: string | undefined;
  while (filter && items.length < count) {
    const page = await sessions.page({ ...filter, archived, cursor, limit: Math.min(MAX_PAGE, count - items.length) });
    items.push(...page.items);
    if (!page.next_cursor) break;
    cursor = page.next_cursor;
  }
  return items;
}

async function loadSlice(by: GroupMode, archived: boolean, wanted: Map<string, number>, include: string[]): Promise<Slice> {
  const bounds = dayBounds();
  const expanded = [...wanted].filter(([id]) => id.startsWith(`${by}:`));
  const [first, ...rest] = await Promise.all([
    sessions.groups({ by, archived, limit: FIRST_PAGE, include: include.join(",") || undefined, ...bounds }),
    ...expanded.map(([id, count]) => loadGroup(id, archived, count, bounds)),
  ]);
  return {
    items: mergeSessions(first.items, ...rest),
    totals: Object.fromEntries(first.groups.map((g) => [groupIdOf(by, g.key), g.total])),
    archivedTotal: first.archived_total,
    expanded: expanded.map(([id]) => id),
  };
}

/** Every archived session's id, for "Delete all". */
export async function allArchivedIds(): Promise<string[]> {
  const ids: string[] = [];
  let cursor: string | undefined;
  do {
    const page = await sessions.page({ archived: true, limit: MAX_PAGE, cursor });
    ids.push(...page.items.map((s) => s.id));
    cursor = page.next_cursor;
  } while (cursor);
  return ids;
}

/**
 * The polled session list (#275): the first page of every sidebar group, whatever "Show more"
 * added, and, wherever they rank, the open chat and all chats that run or wait for approval.
 */
export function useSidebarSessions(selected: string | null, everyday: boolean) {
  const [savedMode, setSavedMode] = useState<GroupMode>(() =>
    localStorage.getItem(GROUP_MODE_KEY) === "project" ? "project" : "recent",
  );
  const groupMode: GroupMode = everyday ? "recent" : savedMode;
  const [inArchive, setInArchive] = useState(false);
  /** What the archive opened with, until the list is loaded with it. */
  const [opened, setOpened] = useState<Slice | null>(null);
  const [loadingMore, setLoadingMore] = useState<string | null>(null);
  // How many unpinned sessions "Show more" asked for, by group id.
  const wanted = useRef({ chats: new Map<string, number>(), archive: new Map<string, number>() });
  // Chats seen at work: asked for by id until they are seen settled, so that their end is noticed.
  const working = useRef<string[]>([]);

  const { data, error, reload } = useResource(async () => {
    const include = [...new Set([...(selected && selected !== "new" ? [selected] : []), ...working.current])];
    const [chats, archive] = await Promise.all([
      loadSlice(groupMode, false, wanted.current.chats, include),
      inArchive ? loadSlice("recent", true, wanted.current.archive, []) : null,
    ]);
    working.current = chats.items.filter((s) => s.active || s.status === "running" || s.status === "needs_approval").map((s) => s.id);
    return { chats, archive };
  }, POLL_MS);

  const archive = inArchive ? (data?.archive ?? opened) : null;
  const items = useMemo(
    () => data && (archive ? mergeSessions(data.chats.items, archive.items) : data.chats.items),
    [data, archive],
  );

  // What to load changed: don't wait for the next poll. (Mounting loads by itself.)
  const missing = !!selected && selected !== "new" && !!items && !items.some((s) => s.id === selected);
  const need = `${groupMode} ${inArchive} ${missing ? selected : ""}`;
  const loadedFor = useRef(need);
  useEffect(() => {
    if (loadedFor.current === need) return;
    loadedFor.current = need;
    void reload();
  }, [need, reload]);

  const setGroupMode = useCallback((next: GroupMode) => {
    setSavedMode(next);
    localStorage.setItem(GROUP_MODE_KEY, next);
  }, []);

  const archiveWanted = useRef(false);
  /** Opens or leaves the archive with `swap`, which sets the state it is given. */
  const showArchive = useCallback(async (show: boolean, swap: (change: () => void) => void) => {
    archiveWanted.current = show;
    const slice = show
      ? await Promise.race([
          loadSlice("recent", true, wanted.current.archive, []).catch(() => null),
          new Promise<null>((done) => window.setTimeout(done, ARCHIVE_WAIT_MS, null)),
        ])
      : null;
    if (archiveWanted.current !== show) return;
    swap(() => {
      setOpened(slice);
      setInArchive(show);
    });
  }, []);

  const showMore = useCallback(
    async (groupId: string) => {
      const counts = inArchive ? wanted.current.archive : wanted.current.chats;
      counts.set(groupId, (counts.get(groupId) ?? FIRST_PAGE) + NEXT_PAGE);
      setLoadingMore(groupId);
      await reload();
      setLoadingMore((id) => (id === groupId ? null : id));
    },
    [inArchive, reload],
  );
  const showLess = useCallback(
    (groupId: string) => {
      (inArchive ? wanted.current.archive : wanted.current.chats).delete(groupId);
      void reload();
    },
    [inArchive, reload],
  );

  const slice = inArchive ? archive : data?.chats;
  return {
    /** `null` until the first load. */
    items,
    error,
    reload,
    groupMode,
    setGroupMode,
    inArchive,
    showArchive,
    archivedTotal: data?.chats.archivedTotal ?? 0,
    /** The shown view (chats or archive) has been loaded. */
    loaded: !!slice,
    totals: slice?.totals,
    expanded: slice?.expanded,
    loadingMore,
    showMore,
    showLess,
  };
}

export type SidebarSessions = ReturnType<typeof useSidebarSessions>;
