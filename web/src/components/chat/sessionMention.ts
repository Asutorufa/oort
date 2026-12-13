import type { SessionMentionCandidate, SessionMentionMode } from "../../api/types";

const SESSION_MODES: SessionMentionMode[] = ["summary", "last_turn", "recent_turns"];

export interface ReferencedSessionMention {
  id: string;
  title: string;
  mode: SessionMentionMode;
  updatedAt: string;
  body: string;
}

const SESSION_MENTION_BLOCK =
  /<referenced_session\s+id="([^"]+)"\s+title="([^"]*)"\s+mode="([^"]+)"\s+updated_at="([^"]*)">\n?([\s\S]*?)\n?<\/referenced_session>\s*/g;

function unescapeAttr(s: string): string {
  return s
    .replace(/&quot;/g, '"')
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&amp;/g, "&");
}

/** Parses `session:<id>` or `session:<id>:<mode>`. */
export function parseSessionMentionPath(path: string): { sessionId: string; mode: SessionMentionMode } | null {
  if (!path.startsWith("session:")) return null;
  const rest = path.slice("session:".length);
  const idx = rest.indexOf(":");
  if (idx < 0) return { sessionId: rest, mode: "summary" };
  const sessionId = rest.slice(0, idx);
  const rawMode = rest.slice(idx + 1);
  const mode: SessionMentionMode =
    rawMode === "last_turn" || rawMode === "recent_turns" || rawMode === "summary" ? rawMode : "summary";
  return { sessionId, mode };
}

export function formatSessionMentionPath(sessionId: string, mode: SessionMentionMode): string {
  return mode === "summary" ? `session:${sessionId}` : `session:${sessionId}:${mode}`;
}

/** True when the `@` query explicitly targets sessions (`@s`, `@s:foo`, `@session`, `@session:foo`). */
export function isSessionOnlyMentionQuery(query: string): boolean {
  const low = query.trim().toLowerCase();
  return low === "s" || low.startsWith("s:") || low === "session" || low.startsWith("session:");
}

export function nextSessionMentionMode(mode: SessionMentionMode): SessionMentionMode {
  const idx = SESSION_MODES.indexOf(mode);
  return SESSION_MODES[(idx + 1) % SESSION_MODES.length];
}

export function estimatedTokensForMode(cand: SessionMentionCandidate, mode: SessionMentionMode): number {
  switch (mode) {
    case "last_turn":
      return cand.estimated_tokens_last_turn;
    case "recent_turns":
      return cand.estimated_tokens_recent_turns;
    case "summary":
    default:
      return cand.estimated_tokens_summary;
  }
}

export function parseReferencedSessions(text: string): {
  sessions: ReferencedSessionMention[];
  rest: string;
} {
  const sessions: ReferencedSessionMention[] = [];
  const rest = text.replace(
    SESSION_MENTION_BLOCK,
    (_m, id: string, title: string, rawMode: string, updatedAt: string, body: string) => {
      const mode: SessionMentionMode =
        rawMode === "last_turn" || rawMode === "recent_turns" || rawMode === "summary"
          ? rawMode
          : "summary";
      sessions.push({
        id: unescapeAttr(id),
        title: unescapeAttr(title) || unescapeAttr(id).slice(0, 8),
        mode,
        updatedAt: unescapeAttr(updatedAt),
        body: body.trim(),
      });
      return "";
    },
  );
  return { sessions, rest };
}
