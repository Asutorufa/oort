import { useEffect, useState, type ReactNode } from "react";
import { errorText, sessions } from "../../api";
import type { ContentPart, SessionDetail, ToolCall, ToolResult, TurnUsage } from "../../api/types";
import { ArrowLeftIcon, ChevronRightIcon, TerminalIcon, XIcon } from "../../brand/Icons";
import { useI18n } from "../../i18n";
import { toolHint } from "../../lib/toolSummary";
import { Collapse } from "../ui";
import { CallTable } from "./InspectorOverview";
import { Markdown } from "./LazyMarkdown";
import { StatusDot, type ToolStatus } from "./ToolCard";

/**
 * Full trace of a subagent session as one flat document (Stitch: Chat — Subagent Timeline &
 * Trace (Redesign)): a title with a tabular metadata line, the prompt as a soft callout, the
 * answer rendered with the chat's Markdown, tool calls merged with their results into compact
 * tracks, and a collapsible runtime footer.
 */
export function TraceView({
  id,
  onBack,
  onClose,
  onInspect,
  embedded = false,
}: {
  id: string;
  onBack?: () => void;
  onClose: () => void;
  onInspect: (t: TurnUsage) => void;
  embedded?: boolean;
}) {
  const [d, setD] = useState<SessionDetail | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const { t } = useI18n();
  useEffect(() => {
    let live = true;
    const load = () =>
      sessions
        .get(id)
        .then((x) => live && setD(x))
        .catch((e) => live && setErr(errorText(e)));
    load();
    const timer = window.setInterval(load, 1500);
    return () => {
      live = false;
      window.clearInterval(timer);
    };
  }, [id]);
  return (
    <div className={`inspector trace-v2 ${embedded ? "is-embedded" : ""}`}>
      <header className="trace-bar">
        {onBack ? (
          <button type="button" className="trace-back" onClick={onBack} aria-label={t("common.back")}>
            <ArrowLeftIcon size={15} />
            <span>{t("traceV2.title")}</span>
          </button>
        ) : (
          <span className="trace-back static">{t("traceV2.title")}</span>
        )}
        <span className="spacer" />
        <span className="sa-pill accent mono" title={id}>
          {id.replace(/-/g, "").slice(0, 6)} · {t("traceV2.readOnly")}
        </span>
        {!embedded && (
          <button className="insp-icon" onClick={onClose} aria-label={t("common.close")}>
            <XIcon size={15} />
          </button>
        )}
      </header>
      <div className="insp-scroll trace-doc">
        {err && <div className="error-text">{err}</div>}
        {!d ? <div className="muted">{t("common.loading")}</div> : <TraceDoc d={d} onInspect={onInspect} />}
      </div>
    </div>
  );
}

function TraceDoc({ d, onInspect }: { d: SessionDetail; onInspect: (t: TurnUsage) => void }) {
  const { t, fmt } = useI18n();
  const results = new Map<string, ToolResult>();
  for (const m of d.raw) for (const p of m.content) if (p.kind === "tool_result") results.set(p.tool_call_id, p);
  const calls = new Set<string>();
  for (const m of d.raw) for (const p of m.content) if (p.kind === "tool_call") calls.add(p.id);
  const agent = d.acp?.agent_name ?? d.model;
  const running = d.status === "running" || d.status === "needs_approval";
  const duration = d.updated_at > d.created_at ? d.updated_at - d.created_at : null;

  // The messages as a flat flow: consecutive tool calls share one track group.
  const flow: ReactNode[] = [];
  let tracks: ToolCall[] = [];
  const flush = (key: string) => {
    if (!tracks.length) return;
    const group = tracks;
    tracks = [];
    flow.push(
      <div key={`tracks-${key}`} className="trace-tracks">
        {group.map((c) => (
          <ToolTrack key={c.id} call={c} result={results.get(c.id)} running={running} />
        ))}
      </div>,
    );
  };
  for (const m of d.raw) {
    m.content.forEach((p: ContentPart, i) => {
      const key = `${m.seq}-${i}`;
      if (p.kind === "tool_call") {
        tracks.push(p);
        return;
      }
      // A result with no call of its own (rare) still shows as a track.
      if (p.kind === "tool_result") {
        if (!calls.has(p.tool_call_id)) tracks.push({ id: p.tool_call_id, name: p.name ?? "tool", arguments: {} });
        return;
      }
      flush(key);
      if (p.kind === "text" && p.text.trim()) {
        flow.push(
          m.role === "user" && !m.tag ? (
            <div key={key} className="trace-prompt">
              <Markdown text={p.text} />
            </div>
          ) : (
            <div key={key} className="trace-answer">
              <Markdown text={m.tag?.text ?? p.text} />
            </div>
          ),
        );
      } else if (p.kind === "thinking" && p.thinking.trim()) {
        flow.push(
          <details key={key} className="trace-think">
            <summary>{t("trace.thinking")}</summary>
            <pre>{p.thinking}</pre>
          </details>,
        );
      }
    });
  }
  flush("end");

  return (
    <>
      <div className="trace-hero">
        <h2>{d.title}</h2>
        <div className="trace-metaline">
          {[
            agent,
            t("traceV2.depth", { depth: d.lineage.depth }),
            t("subagent.turns", { count: d.turn }),
            duration != null ? fmt.ms(duration) : null,
            t("traceV2.cache", { cache: fmt.percent(d.usage.cache_hit_rate) }),
          ]
            .filter(Boolean)
            .map((x, i) => (
              <span key={i}>
                {i > 0 && <span className="sep">·</span>}
                {x}
              </span>
            ))}
        </div>
      </div>
      {d.system_prompt && (
        <details className="trace-think">
          <summary>{t("trace.systemPrompt")}</summary>
          <pre>{d.system_prompt}</pre>
        </details>
      )}
      <div className="trace-flow">{flow}</div>
      <TraceStateFooter d={d} onInspect={onInspect} />
    </>
  );
}

/** A tool call and its result as one compact, expandable row. */
function ToolTrack({ call, result, running }: { call: ToolCall; result?: ToolResult; running: boolean }) {
  const [open, setOpen] = useState(!!result?.is_error);
  const hint = toolHint(call.name, call.arguments);
  const state: ToolStatus = result ? (result.is_error ? "error" : "ok") : running ? "running" : "pending";
  const args = call.arguments && typeof call.arguments === "object" && Object.keys(call.arguments).length ? JSON.stringify(call.arguments, null, 2) : null;
  const toggle = () => setOpen((v) => !v);
  return (
    <div className={`trace-track ${open ? "open" : ""} ${state}`}>
      <div
        className="trace-track-row"
        role="button"
        tabIndex={0}
        aria-expanded={open}
        onClick={toggle}
        onKeyDown={(e) => (e.key === "Enter" || e.key === " ") && (e.preventDefault(), toggle())}
      >
        <span className="trace-track-icon" aria-hidden="true">
          <TerminalIcon size={14} />
        </span>
        <span className="trace-track-cmd" title={call.name}>
          {hint || call.name}
        </span>
        <span className="trace-track-end">
          {hint && <span className="trace-track-name">{call.name}</span>}
          <StatusDot state={state} />
          <span className="sa-chev" aria-hidden="true">
            <ChevronRightIcon size={14} />
          </span>
        </span>
      </div>
      <Collapse open={open}>
        <div className={`trace-track-out ${result?.is_error ? "error" : ""}`}>
          {args && <pre className="trace-track-args">{args}</pre>}
          {result && <pre>{result.content}</pre>}
        </div>
      </Collapse>
    </div>
  );
}

/** Runtime state and tokens, folded into a compact footer under a hairline. */
function TraceStateFooter({ d, onInspect }: { d: SessionDetail; onInspect: (t: TurnUsage) => void }) {
  const { t, fmt } = useI18n();
  const [open, setOpen] = useState(true);
  const { usage } = d;
  const mcp = d.settings.mcp_servers.map((s) => s.prefix).join(", ");
  const phase = d.phase.phase === "halted" ? `halted (${d.phase.reason})` : d.phase.phase;
  return (
    <section className={`trace-state ${open ? "open" : ""}`} aria-label={t("debug.state")}>
      <button type="button" className="trace-state-head" aria-expanded={open} title={t("traceV2.toggleState")} onClick={() => setOpen((v) => !v)}>
        <span className="trace-state-label">{t("debug.state")}</span>
        <span className={`sa-pill mono ${d.phase.phase === "halted" ? "error" : "neutral"}`}>{phase}</span>
        <span className="spacer" />
        <span className="sa-chev" aria-hidden="true">
          <ChevronRightIcon size={14} />
        </span>
      </button>
      <Collapse open={open}>
        <div className="trace-state-body">
          <dl className="trace-state-grid">
            <div>
              <dt>{t("debug.turnsCalls")}</dt>
              <dd>
                {fmt.number(d.turn)} / {fmt.number(usage.ledger.llm_calls)}
              </dd>
            </div>
            <div>
              <dt>{t("debug.tools")}</dt>
              <dd title={d.tools.map((x) => x.name).join("\n")}>
                {fmt.number(d.tools.length)}
                {mcp && ` · MCP: ${mcp}`}
              </dd>
            </div>
            <div>
              <dt>{t("debug.queued")}</dt>
              <dd>{fmt.number(d.pending_steers)}</dd>
            </div>
            <div>
              <dt>{t("debug.tokens")}</dt>
              <dd className={usage.total.calls === 0 ? "dim" : ""} title={t("debug.inOut")}>
                {fmt.number(usage.ledger.total_input_tokens)} / {fmt.number(usage.ledger.total_output_tokens)}
              </dd>
            </div>
          </dl>
          {/* Per-call rows only when there are calls: no empty-state line taking up height. */}
          {usage.total.calls > 0 && <CallTable detail={d} onInspect={onInspect} />}
        </div>
      </Collapse>
    </section>
  );
}
