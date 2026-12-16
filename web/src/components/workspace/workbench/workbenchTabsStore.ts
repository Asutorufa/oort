import type { OpenEditorTab } from "./EditorArea";
import { EMPTY_NAV_HISTORY, type NavHistoryState } from "./codeNav";

export interface SessionTabsSnapshot {
  tabs: OpenEditorTab[];
  activeTabKey: string | null;
  navHistory: NavHistoryState;
  tabUseSeq: number;
}

interface StoredTabMeta {
  key: string;
  root: string;
  worktreeId?: string;
  path: string;
  lastUsedAt?: number;
}

interface StoredTabsPayload {
  tabs: StoredTabMeta[];
  activeTabKey: string | null;
}

const MAX_CACHED_SESSIONS = 8;
const MAX_STORED_TABS = 24;
const TABS_KEY = (sessionId: string) => `oort.wb.tabs.${sessionId}`;

const memoryStore = new Map<string, SessionTabsSnapshot>();

function readStoredTabs(sessionId: string): SessionTabsSnapshot | null {
  try {
    const raw = localStorage.getItem(TABS_KEY(sessionId));
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<StoredTabsPayload>;
    if (!Array.isArray(parsed.tabs) || parsed.tabs.length === 0) return null;
    const tabs: OpenEditorTab[] = [];
    for (const item of parsed.tabs.slice(0, MAX_STORED_TABS)) {
      if (!item || typeof item.key !== "string" || typeof item.path !== "string") continue;
      if (item.root === "__external__") continue;
      tabs.push({
        key: item.key,
        root: typeof item.root === "string" ? item.root : "",
        worktreeId: typeof item.worktreeId === "string" ? item.worktreeId : undefined,
        path: item.path,
        content: "",
        savedContent: "",
        etag: "",
        sizeBytes: 0,
        isBinary: false,
        truncated: false,
        readOnly: false,
        conflict: null,
        evicted: true,
        lastUsedAt: typeof item.lastUsedAt === "number" ? item.lastUsedAt : 0,
      });
    }
    if (tabs.length === 0) return null;
    const activeTabKey =
      typeof parsed.activeTabKey === "string" && tabs.some((t) => t.key === parsed.activeTabKey)
        ? parsed.activeTabKey
        : tabs[tabs.length - 1].key;
    const maxSeq = tabs.reduce((m, t) => Math.max(m, t.lastUsedAt ?? 0), 0);
    return { tabs, activeTabKey, navHistory: EMPTY_NAV_HISTORY, tabUseSeq: maxSeq };
  } catch {
    return null;
  }
}

export function loadSessionTabs(sessionId: string): SessionTabsSnapshot {
  const mem = memoryStore.get(sessionId);
  if (mem) return mem;
  const stored = readStoredTabs(sessionId);
  if (stored) return stored;
  return { tabs: [], activeTabKey: null, navHistory: EMPTY_NAV_HISTORY, tabUseSeq: 0 };
}

export function saveSessionTabs(sessionId: string, snapshot: SessionTabsSnapshot): void {
  if (memoryStore.size >= MAX_CACHED_SESSIONS && !memoryStore.has(sessionId)) {
    const oldest = memoryStore.keys().next().value;
    if (oldest !== undefined) memoryStore.delete(oldest);
  }
  memoryStore.set(sessionId, snapshot);

  try {
    const persisted = snapshot.tabs
      .filter((t) => t.root !== "__external__")
      .slice(-MAX_STORED_TABS)
      .map<StoredTabMeta>((t) => ({
        key: t.key,
        root: t.root,
        worktreeId: t.worktreeId,
        path: t.path,
        lastUsedAt: t.lastUsedAt,
      }));
    if (persisted.length === 0) {
      localStorage.removeItem(TABS_KEY(sessionId));
    } else {
      const payload: StoredTabsPayload = {
        tabs: persisted,
        activeTabKey:
          snapshot.activeTabKey && persisted.some((t) => t.key === snapshot.activeTabKey)
            ? snapshot.activeTabKey
            : persisted[persisted.length - 1].key,
      };
      localStorage.setItem(TABS_KEY(sessionId), JSON.stringify(payload));
    }
  } catch {
    // Private mode / quota.
  }
}
