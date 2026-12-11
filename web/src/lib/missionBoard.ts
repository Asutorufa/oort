/** Pure state helpers of the Mission Control board (#199). */
import type {
  AccountQuota,
  BoardCounts,
  BoardEvent,
  CardProtocol,
  CardStatus,
  MissionSessionCard,
} from "../api/missionControl.ts";

export interface BoardState {
  cards: Record<string, MissionSessionCard>;
  quotas: AccountQuota[];
  counts: BoardCounts | null;
}

/** Window event: focus the board filter (the palette shortcut while Mission Control is open). */
export const MISSION_FOCUS_SEARCH = "oort:mission-focus-search";

export const EMPTY_BOARD: BoardState = { cards: {}, quotas: [], counts: null };

export type ProtocolFilter = "all" | CardProtocol;

export interface BoardFilter {
  /** `null`: every project. */
  project: string | null;
  protocol: ProtocolFilter;
  query: string;
}

/** Applies one stream message; unknown kinds leave the state alone. */
export function applyBoardEvent(state: BoardState, ev: BoardEvent): BoardState {
  switch (ev.kind) {
    case "snapshot":
      return {
        cards: Object.fromEntries(ev.cards.map((c) => [c.session_id, c])),
        quotas: ev.account_quotas,
        counts: ev.counts,
      };
    case "card_upsert":
      return { ...state, cards: { ...state.cards, [ev.card.session_id]: ev.card } };
    case "card_removed": {
      if (!(ev.session_id in state.cards)) return state;
      const cards = { ...state.cards };
      delete cards[ev.session_id];
      return { ...state, cards };
    }
    case "quota_updated":
      return { ...state, quotas: ev.account_quotas };
    case "counts_updated":
      return { ...state, counts: ev.counts };
    default:
      return state;
  }
}

/** Cards matching the filters: project, protocol and free text (title, branch, agent, model). */
export function filterCards(cards: MissionSessionCard[], f: BoardFilter): MissionSessionCard[] {
  const q = f.query.trim().toLowerCase();
  return cards.filter((c) => {
    if (f.project && c.project_id !== f.project) return false;
    if (f.protocol !== "all" && c.protocol !== f.protocol) return false;
    if (!q) return true;
    const hay = [c.title, c.workspace?.label, c.workspace?.branch, c.agent_name, c.model, c.step]
      .filter(Boolean)
      .join(" ")
      .toLowerCase();
    return hay.includes(q);
  });
}

/** Pinned first, then the most recently updated. */
export function sortCards(cards: MissionSessionCard[]): MissionSessionCard[] {
  return [...cards].sort((a, b) => Number(b.pinned) - Number(a.pinned) || b.updated_at - a.updated_at);
}

/** Cards by board column, each sorted. */
export function groupByStatus(cards: MissionSessionCard[]): Record<CardStatus, MissionSessionCard[]> {
  const out: Record<CardStatus, MissionSessionCard[]> = { needs_approval: [], running: [], idle: [], halted: [] };
  for (const c of sortCards(cards)) out[c.status].push(c);
  return out;
}

/** Requests the server marked as safe to approve together. */
export function batchItems(cards: MissionSessionCard[]): { session_id: string; request_id: string }[] {
  return cards.flatMap((c) =>
    c.pending_requests.filter((r) => r.batch_eligible).map((r) => ({ session_id: c.session_id, request_id: r.request_id })),
  );
}

/** A goal's progress as a percentage, from `68%`, `0.68` or `3/5` (null when it says neither). */
export function goalPercent(progress: string | undefined | null): number | null {
  if (!progress) return null;
  const pct = progress.match(/(\d+(?:\.\d+)?)\s*%/);
  if (pct) return clampPct(Number(pct[1]));
  const frac = progress.match(/(\d+)\s*\/\s*(\d+)/);
  if (frac && Number(frac[2]) > 0) return clampPct((Number(frac[1]) / Number(frac[2])) * 100);
  const ratio = progress.trim().match(/^0?\.\d+$|^1(?:\.0+)?$/);
  if (ratio) return clampPct(Number(progress) * 100);
  return null;
}

const clampPct = (n: number) => Math.max(0, Math.min(100, Math.round(n)));

/** `00:48`, `04:12`, `1:05:00`, and from a day on `11d 4h`. */
export function formatElapsed(secs: number): string {
  const s = Math.max(0, Math.floor(secs));
  const h = Math.floor(s / 3600);
  if (h >= 24) return `${Math.floor(h / 24)}d ${h % 24}h`;
  const m = Math.floor((s % 3600) / 60);
  const pad = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(s % 60)}` : `${pad(m)}:${pad(s % 60)}`;
}

/** `$0.62`, `<$0.01`. */
export function formatCost(usd: number | undefined | null): string | null {
  if (usd == null || usd <= 0) return null;
  if (usd < 0.01) return "<$0.01";
  return `$${usd.toFixed(2)}`;
}

/** Whether a card needs the drawer rather than inline buttons (answers, secrets). */
export function needsDrawer(c: MissionSessionCard): boolean {
  return c.pending_requests.some((r) => r.kind === "elicitation" || r.is_secret);
}

/** The project ids present on the board, in the user's project order. */
export function boardProjects(cards: MissionSessionCard[], order: { id: string; name: string }[]): { id: string; name: string }[] {
  const present = new Set(cards.map((c) => c.project_id).filter((p): p is string => !!p));
  return order.filter((p) => present.has(p.id));
}

/**
 * A tool call summary for display: one that is a JSON object (an older server, or arguments with
 * no command or path) reads as `key: value · key: value` instead of raw JSON.
 */
export function readableSummary(summary: string): string {
  const s = summary.trim();
  if (!s.startsWith("{")) return summary;
  let v: unknown;
  try {
    v = JSON.parse(s);
  } catch {
    return summary;
  }
  if (!v || typeof v !== "object" || Array.isArray(v)) return summary;
  const scalar = (x: unknown): string =>
    typeof x === "string" ? x : Array.isArray(x) ? x.map(scalar).join(", ") : x && typeof x === "object" ? JSON.stringify(x) : String(x);
  const parts = Object.entries(v as Record<string, unknown>)
    .filter(([, x]) => x != null)
    .map(([k, x]) => `${k}: ${scalar(x)}`);
  return parts.length ? parts.join(" · ") : summary;
}

export interface BoardKpis {
  running: number;
  worktree_files: number;
  spend_usd: number;
}

/** The KPI strip for the cards on screen (used while a filter narrows the board). */
export function boardKpis(cards: MissionSessionCard[]): BoardKpis {
  let running = 0;
  let files = 0;
  let spend = 0;
  for (const c of cards) {
    if (c.status === "running") running += 1;
    files += c.diff_summary?.files ?? 0;
    spend += c.metrics.cost_usd ?? 0;
  }
  return { running, worktree_files: files, spend_usd: spend };
}
