import { useMemo } from "react";
import type { ToolCall, ToolResult } from "../../api/types";
import { ArrowUpRightIcon, HistoryIcon, SearchIcon } from "../../brand/Icons";
import { useI18n } from "../../i18n";
import { formatBytes } from "../../lib/toolSummary";
import { ToolCard, type ToolStatus } from "./ToolCard";

interface HistoryHit {
  session_id: string;
  session_title?: string | null;
  is_subagent?: boolean;
  seq: number;
  role: string;
  created_at: number;
  compacted: boolean;
  snippet: string;
}

interface SearchHistoryPayload {
  query?: string;
  scope?: "current" | "all";
  before_compaction_only?: boolean;
  total_hits?: number;
  hits?: HistoryHit[];
}

interface ReadMessagesPayload {
  session_id?: string;
  from_seq?: number;
  to_seq?: number;
  count?: number;
  include_tool_outputs?: boolean;
  messages?: Array<{
    seq: number;
    role: string;
    created_at: number;
    blocks?: unknown[];
  }>;
}

export function isHistoryTool(name: string): boolean {
  return name === "search_session_history" || name === "read_session_messages";
}

/**
 * Timeline rows for `search_session_history` and `read_session_messages` (#95): the query or
 * range in the row, the hit list with `#seq` jump buttons or the replayed messages in the panel.
 */
export function HistoryToolCard({
  sessionId,
  call,
  result,
  running,
  ms,
  onJumpToSeq,
  compact,
}: {
  compact?: boolean;
  sessionId: string;
  call: ToolCall;
  result?: ToolResult;
  running: boolean;
  ms?: number;
  onJumpToSeq?: (seq: number) => void;
}) {
  const { t, fmt } = useI18n();
  const state: ToolStatus = result ? (result.is_error ? "error" : "ok") : running ? "running" : "pending";
  const args = (call.arguments && typeof call.arguments === "object" ? call.arguments : {}) as Record<string, unknown>;

  const parsed = useMemo(() => {
    if (!result || result.is_error) return null;
    try {
      return JSON.parse(result.content) as SearchHistoryPayload & ReadMessagesPayload;
    } catch {
      return null;
    }
  }, [result]);

  if (call.name === "search_session_history") {
    const query = (typeof parsed?.query === "string" ? parsed.query : typeof args.query === "string" ? args.query : "").trim();
    const beforeCompaction = Boolean(parsed?.before_compaction_only ?? args.before_compaction_only);
    const scope = (parsed?.scope ?? args.scope) === "all" ? "all" : "current";
    const hits = Array.isArray(parsed?.hits) ? parsed.hits : [];
    const hitCount = typeof parsed?.total_hits === "number" ? parsed.total_hits : hits.length;
    const hint = [query && `\u201c${query}\u201d`, result && !result.is_error ? t("history.hits", { count: hitCount }) : null].filter(Boolean).join(" · ");

    return (
      <ToolCard
        state={state}
        icon={<SearchIcon size={14} />}
        name="search_session_history"
        hint={hint}
        meta={ms != null ? fmt.ms(ms) : undefined}
        compact={compact}
        badge={
          <>
            {beforeCompaction && <span className="tl-chip">{t("history.preCompaction")}</span>}
            {scope === "all" && <span className="tl-chip">{t("history.crossSession")}</span>}
          </>
        }
        raw={{ input: call.arguments, result: parsed ?? result?.content ?? null }}
      >
        {result?.is_error ? (
          <pre className="tl-out error-text">{result.content}</pre>
        ) : hits.length > 0 ? (
          <ul className="history-hit-list">
            {hits.map((hit) => {
              const inCurrent = hit.session_id === sessionId;
              return (
                <li key={`${hit.session_id}:${hit.seq}`} className="history-hit-row">
                  <div className="history-hit-main">
                    <button
                      type="button"
                      className="history-seq-btn"
                      disabled={!inCurrent || !onJumpToSeq}
                      title={inCurrent ? t("history.scrollTo", { seq: hit.seq }) : hit.session_title ?? hit.session_id}
                      onClick={() => inCurrent && onJumpToSeq?.(hit.seq)}
                    >
                      #{hit.seq}
                    </button>
                    <span className="history-role-pill">{hit.role}</span>
                    {!inCurrent && hit.session_title && <span className="history-session-pill">{hit.session_title}</span>}
                    <span className="history-snippet" title={hit.snippet}>
                      {hit.snippet}
                    </span>
                  </div>
                  {inCurrent && onJumpToSeq && (
                    <button type="button" className="history-jump-btn" onClick={() => onJumpToSeq(hit.seq)}>
                      <span>{t("history.jump")}</span>
                      <ArrowUpRightIcon size={12} />
                    </button>
                  )}
                </li>
              );
            })}
          </ul>
        ) : (
          <div className="tl-empty">{result ? t("history.noHits") : t("thread.toolRunning")}</div>
        )}
      </ToolCard>
    );
  }

  // read_session_messages
  const fromSeq = typeof parsed?.from_seq === "number" ? parsed.from_seq : typeof args.from_seq === "number" ? args.from_seq : undefined;
  const toSeq = typeof parsed?.to_seq === "number" ? parsed.to_seq : typeof args.to_seq === "number" ? args.to_seq : undefined;
  const rangeLabel = fromSeq != null && toSeq != null ? `#${fromSeq}–#${toSeq}` : undefined;
  const count = typeof parsed?.count === "number" ? parsed.count : Array.isArray(parsed?.messages) ? parsed.messages.length : undefined;
  const targetSession = typeof parsed?.session_id === "string" ? parsed.session_id : typeof args.session_id === "string" ? args.session_id : sessionId;
  const inCurrent = targetSession === sessionId;
  const hint = [
    rangeLabel,
    count != null ? t("history.messagesCount", { count }) : null,
    result && !result.is_error ? formatBytes(new TextEncoder().encode(result.content).length) : null,
  ]
    .filter(Boolean)
    .join(" · ");
  const replayed = result && !result.is_error && fromSeq != null && toSeq != null;

  return (
    <ToolCard
      state={state}
      icon={<HistoryIcon size={14} />}
      name="read_session_messages"
      hint={hint}
      meta={ms != null ? fmt.ms(ms) : undefined}
      compact={compact}
      context={replayed ? t("history.replayedSummary", { from: fromSeq, to: toSeq }) : undefined}
      action={
        replayed && inCurrent && onJumpToSeq ? (
          <button type="button" className="tl-link" onClick={() => onJumpToSeq(fromSeq)}>
            {t("history.scrollTo", { seq: fromSeq })}
          </button>
        ) : undefined
      }
      raw={{ input: call.arguments, result: parsed ?? result?.content ?? null }}
    >
      {result ? (
        <pre className={`tl-out ${result.is_error ? "error-text" : ""}`}>{result.content}</pre>
      ) : (
        <div className="tl-empty">{t("thread.toolRunning")}</div>
      )}
    </ToolCard>
  );
}
