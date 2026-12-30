/** Pure helpers of the Mission Control Focus layout (#199): zones, scopes and labels. */
import type { MissionSessionCard, PendingRequest } from "../api/missionControl.ts";
import type { PendingApproval } from "../api/types/session.ts";

/** A session halted longer ago than this is history: it moves from the upper zone to the list. */
export const HALTED_FRESH_MS = 24 * 60 * 60 * 1000;

export interface Zones {
  /** Waiting for the user, recently halted, then running. */
  active: MissionSessionCard[];
  /** At rest. */
  standby: MissionSessionCard[];
}

const RANK = { needs_approval: 0, halted: 1, running: 2, idle: 3 } as const;

/** Splits the (already sorted) cards into the upper and lower zones. */
export function splitZones(cards: MissionSessionCard[], now: number): Zones {
  const active: MissionSessionCard[] = [];
  const standby: MissionSessionCard[] = [];
  for (const c of cards) {
    const rests = c.status === "idle" || (c.status === "halted" && now - c.updated_at > HALTED_FRESH_MS);
    (rests ? standby : active).push(c);
  }
  // `sort` is stable: within a status the order above stays.
  active.sort((a, b) => RANK[a.status] - RANK[b.status]);
  return { active, standby };
}

/** A yes/no request, as opposed to a question or a secret that needs an answer. */
export const isApproval = (r: PendingRequest) => r.kind === "approval" && !r.is_secret;

/** Every approval waiting on these cards, in card order. */
export function pendingApprovals(cards: MissionSessionCard[]): { session_id: string; request_id: string }[] {
  return cards.flatMap((c) =>
    c.pending_requests.filter(isApproval).map((r) => ({ session_id: c.session_id, request_id: r.request_id })),
  );
}

export type Scope = "all" | "work" | "casual";

const CASUAL_WORDS = [
  "hi", "hey", "hello", "world", "yo", "testing", "test", "ping", "foo", "bar", "asdf", "thanks", "ok",
  "casual", "greetings", "greeting", "small talk", "chat",
  "こんにちは", "こんばんは", "おはようございます", "おはよう", "ありがとう", "挨拶", "あいさつ", "雑談", "テスト",
  "안녕하세요", "안녕", "인사", "잡담", "테스트",
  "你好", "您好", "测试",
];
const CASUAL_TITLE = new RegExp(`^(?:(?:${CASUAL_WORDS.join("|")})(?:[\\s\\d\\p{P}\\p{S}]+|$))+$`, "iu");

/**
 * Small talk or a quick test: the title says nothing but a greeting or "test", and the session
 * left nothing behind (no worktree, no changes, not pinned). Deliberately narrow, because the
 * list offers to select and delete these together.
 */
export function isCasual(c: MissionSessionCard): boolean {
  if (c.pinned || c.goal || c.workspace?.kind === "worktree" || c.workspace?.kind === "ssh" || c.workspace?.kind === "node") return false;
  if ((c.diff_summary?.files ?? 0) > 0) return false;
  const title = c.title.trim();
  return title.length > 0 && title.length <= 40 && CASUAL_TITLE.test(title);
}

export function inScope(c: MissionSessionCard, scope: Scope): boolean {
  return scope === "all" || isCasual(c) === (scope === "casual");
}

/** Where a session works: its project and `local` / branch / remote machine; `null` when it has neither. */
export function placeOf(c: MissionSessionCard, projectName?: string): { project?: string; place?: string } | null {
  const w = c.workspace;
  const project = projectName || (w?.kind === "local" ? w.label : undefined) || undefined;
  const place = !w ? undefined : w.kind === "worktree" ? w.branch || w.label : w.kind === "ssh" || w.kind === "node" ? `${w.kind}: ${w.label}` : "local";
  return project || place ? { project, place: place || undefined } : null;
}

/** Coarse age: `<1m`, `18m`, `5h`, `3d`. */
export function formatAge(ms: number): string {
  const m = Math.floor(Math.max(0, ms) / 60000);
  if (m < 1) return "<1m";
  if (m < 60) return `${m}m`;
  const h = Math.floor(m / 60);
  return h < 24 ? `${h}h` : `${Math.floor(h / 24)}d`;
}

/** The row `step` away from `current`, clamped to the list (the first row when nothing is current). */
export function moveCursor(ids: string[], current: string | null, step: 1 | -1): string | null {
  if (ids.length === 0) return null;
  const i = current ? ids.indexOf(current) : -1;
  if (i < 0) return ids[step > 0 ? 0 : ids.length - 1];
  return ids[Math.max(0, Math.min(ids.length - 1, i + step))];
}

export interface DiffLine {
  kind: "meta" | "hunk" | "add" | "del" | "";
  text: string;
}

export function diffLines(diff: string): DiffLine[] {
  return diff
    .replace(/\n$/, "")
    .split("\n")
    .map((text) => ({
      text,
      kind: text.startsWith("+++") || text.startsWith("---") ? "meta" : text.startsWith("@@") ? "hunk" : text.startsWith("+") ? "add" : text.startsWith("-") ? "del" : "",
    }));
}

/** The first changed lines of a diff, with up to one line of context before them. */
export function diffExcerpt(diff: string, max: number): DiffLine[] {
  const body = diffLines(diff).filter((l) => l.kind !== "meta" && l.kind !== "hunk");
  const first = body.findIndex((l) => l.kind !== "");
  return body.slice(Math.max(0, first - 1), Math.max(0, first - 1) + max);
}

/** What a pending call would do, as a card shows it. */
export interface RequestView {
  /** Replaces the tool name (the title of an approval widget). */
  title?: string;
  /** Plain words for the change. */
  note?: string;
  path?: string;
  diff?: string;
  created?: boolean;
  command?: string;
  error?: string;
}

/**
 * Reads the server's preview or, for an `approval_diff` widget (it has none, being its own
 * preview), the diff in the call's arguments. `null`: only the summary is left to show.
 */
export function requestView(p: Pick<PendingApproval, "call" | "preview"> | undefined): RequestView | null {
  const v = p?.preview;
  if (v?.kind === "diff" && v.diff) return { path: v.path, diff: v.diff, created: v.created };
  if (v?.kind === "command") return { command: v.command };
  if (v?.kind === "error") return { error: v.error };
  const args = p?.call.arguments as { widget_type?: unknown; title?: unknown; data?: Record<string, unknown> } | null | undefined;
  const data = args?.data;
  if (args?.widget_type !== "approval_diff" || typeof data?.diff !== "string") return null;
  const text = (x: unknown) => (typeof x === "string" && x.trim() ? x : undefined);
  const files = Array.isArray(data.files) ? data.files.map(String) : [];
  return {
    title: text(args.title),
    note: text(data.summary),
    path: files.join(", ") || /^\+\+\+ (?:b\/)?(\S+)/m.exec(data.diff)?.[1],
    diff: data.diff,
  };
}
