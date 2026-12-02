import { useMemo, useState } from "react";
import type { ToolCall, ToolResult } from "../../api/types";
import { ArrowUpRightIcon, ChevronDown, HistoryIcon, SearchIcon } from "../../brand/Icons";
import { useI18n } from "../../i18n";
import { JsonView } from "../common";
import { Collapse } from "../ui";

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

function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MB`;
}

export function isHistoryTool(name: string): boolean {
  return name === "search_session_history" || name === "read_session_messages";
}

/**
 * Specialized ToolCard for `search_session_history` and `read_session_messages` (#95).
 * Matches the Stitch reference: query/range pills, hit list with clickable `#seq` jump buttons,
 * and replay summary with "Scroll to #seq".
 */
export function HistoryToolCard({
  sessionId,
  call,
  result,
  running,
  ms,
  onJumpToSeq,
}: {
  sessionId: string;
  call: ToolCall;
  result?: ToolResult;
  running: boolean;
  ms?: number;
  onJumpToSeq?: (seq: number) => void;
}) {
  const { t, fmt } = useI18n();
  const state = result ? (result.is_error ? "error" : "ok") : running ? "running" : "pending";
  const args = (call.arguments && typeof call.arguments === "object" ? call.arguments : {}) as Record<string, unknown>;

  const parsed = useMemo(() => {
    if (!result || result.is_error) return null;
    try {
      return JSON.parse(result.content) as SearchHistoryPayload & ReadMessagesPayload;
    } catch {
      return null;
    }
  }, [result]);

  // Open search hit list by default when hits are found; keep raw replay details collapsed by default.
  const [open, setOpen] = useState(call.name === "search_session_history");

  if (call.name === "search_session_history") {
    const query = (typeof parsed?.query === "string" ? parsed.query : typeof args.query === "string" ? args.query : "").trim();
    const beforeCompaction = Boolean(parsed?.before_compaction_only ?? args.before_compaction_only);
    const scope = (parsed?.scope ?? args.scope) === "all" ? "all" : "current";
    const hits = Array.isArray(parsed?.hits) ? parsed.hits : [];
    const hitCount = typeof parsed?.total_hits === "number" ? parsed.total_hits : hits.length;
    const metaParts: string[] = [];
    if (result && !result.is_error) metaParts.push(t("history.hits", { count: hitCount }));
    if (ms != null) metaParts.push(fmt.ms(ms));

    return (
      <div className={`tool-card history-card ${state} ${open ? "open" : ""}`}>
        <button type="button" className="tool-card-head history-card-head" aria-expanded={open} onClick={() => setOpen(!open)}>
          <span className="tool-card-icon">
            <SearchIcon size={13} />
          </span>
          <span className="tool-card-name">search_session_history</span>
          {query && <span className="history-query-pill">&ldquo;{query}&rdquo;</span>}
          {beforeCompaction && <span className="history-accent-pill">{t("history.preCompaction")}</span>}
          {scope === "all" && <span className="history-muted-pill">{t("history.crossSession")}</span>}
          <span className="spacer" />
          {metaParts.length > 0 && <span className={`history-meta-ok ${state === "error" ? "error-text" : ""}`}>{metaParts.join(" · ")}</span>}
          <span className="tool-card-chev">
            <ChevronDown size={13} />
          </span>
        </button>

        <Collapse open={open}>
          <div className="history-card-body">
            {result?.is_error ? (
              <div className="tool-detail">
                <pre className="error-text">{result.content}</pre>
              </div>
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
            ) : result ? (
              <div className="history-empty">{t("history.noHits")}</div>
            ) : (
              <div className="tool-detail">
                <JsonView value={args} />
              </div>
            )}
          </div>
        </Collapse>
      </div>
    );
  }

  // read_session_messages
  const fromSeq = typeof parsed?.from_seq === "number" ? parsed.from_seq : typeof args.from_seq === "number" ? args.from_seq : undefined;
  const toSeq = typeof parsed?.to_seq === "number" ? parsed.to_seq : typeof args.to_seq === "number" ? args.to_seq : undefined;
  const rangeLabel = fromSeq != null && toSeq != null ? `#${fromSeq}–#${toSeq}` : undefined;
  const count = typeof parsed?.count === "number" ? parsed.count : Array.isArray(parsed?.messages) ? parsed.messages.length : undefined;
  const targetSession = typeof parsed?.session_id === "string" ? parsed.session_id : typeof args.session_id === "string" ? args.session_id : sessionId;
  const inCurrent = targetSession === sessionId;
  const metaParts: string[] = [];
  if (count != null) metaParts.push(t("history.messagesCount", { count }));
  if (result && !result.is_error) metaParts.push(formatBytes(new TextEncoder().encode(result.content).length));
  else if (ms != null) metaParts.push(fmt.ms(ms));

  return (
    <div className={`tool-card history-card ${state} ${open ? "open" : ""}`}>
      <button type="button" className="tool-card-head history-card-head" aria-expanded={open} onClick={() => setOpen(!open)}>
        <span className="tool-card-icon">
          <HistoryIcon size={13} />
        </span>
        <span className="tool-card-name">read_session_messages</span>
        {rangeLabel && <span className="history-accent-pill mono">{rangeLabel}</span>}
        <span className="spacer" />
        {metaParts.length > 0 && <span className={`history-meta-ok ${state === "error" ? "error-text" : ""}`}>{metaParts.join(" · ")}</span>}
        <span className="tool-card-chev">
          <ChevronDown size={13} />
        </span>
      </button>

      {result && !result.is_error && fromSeq != null && toSeq != null && (
        <div className="history-replay-bar">
          <span className="history-replay-summary">{t("history.replayedSummary", { from: fromSeq, to: toSeq })}</span>
          {inCurrent && onJumpToSeq && (
            <button type="button" className="history-scroll-btn" onClick={() => onJumpToSeq(fromSeq)}>
              {t("history.scrollTo", { seq: fromSeq })}
            </button>
          )}
        </div>
      )}

      <Collapse open={open}>
        <div className="tool-detail">
          {result ? (
            <pre className={result.is_error ? "error-text" : ""}>{result.content}</pre>
          ) : (
            <JsonView value={args} />
          )}
        </div>
      </Collapse>
    </div>
  );
}
