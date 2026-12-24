import { motion } from "motion/react";
import { useRef, useState } from "react";
import { sessions } from "../../api";
import type { SessionDetail, TurnUsage } from "../../api/types";
import { RefreshIcon, XIcon } from "../../brand/Icons";
import type { ConnState, LogEntry } from "../../hooks/useSessionStream";
import { useI18n, type Key } from "../../i18n";
import { spring } from "../../lib/motion";
import { selectedIn, sideOfNext, slidePane } from "../../lib/paneSlide";
import { Collapse } from "../ui";
import { formatTpsNumber, turnTokensPerSec } from "../../lib/tokensPerSec";
import { ContextBar, ContextList } from "./ContextBreakdown";
import { HistoryTab } from "./InspectorHistory";
import type { HookRun } from "../../api/plugins";
import { LogTab } from "./InspectorLog";
import { Overview } from "./InspectorOverview";
import { TraceView } from "./InspectorTrace";

type Tab = "overview" | "history" | "log";
const TABS: { id: Tab; label: Key }[] = [
  { id: "overview", label: "insp.tab.overview" },
  { id: "history", label: "debug.history" },
  { id: "log", label: "insp.tab.log" },
];
/** How long the history tab waits for its messages, so that they come in with it. */
const HISTORY_WAIT_MS = 400;

/** Right-hand drawer with the internals: a fixed summary, then overview, history and event log tabs. */
export function Inspector({
  detail,
  log,
  hooks,
  conn,
  trace,
  onCloseTrace,
  onInspect,
  compacting,
  onCompact,
  onStop,
  onRefreshPrefix,
  onClose,
  embedded = false,
}: {
  detail: SessionDetail;
  log: LogEntry[];
  hooks: HookRun[];
  conn: ConnState;
  /** A subagent session to show instead of this one. */
  trace?: string | null;
  onCloseTrace?: () => void;
  onInspect: (t: TurnUsage) => void;
  compacting: boolean;
  onCompact: () => void;
  onStop: () => void;
  /** "Refresh tools & prompt" (absent for external agents and subagents). */
  onRefreshPrefix?: () => void;
  onClose: () => void;
  /** True when rendered inside the Workspace Workbench pane (suppresses outer card chrome & duplicate header). */
  embedded?: boolean;
}) {
  const { t } = useI18n();
  const [tab, setTab] = useState<Tab>("overview");
  const tabs = useRef<HTMLDivElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const wanted = useRef<Tab>(tab);
  const history = useRef<Promise<SessionDetail> | null>(null);
  /** The tabs' contents slide past each other the way the line under them goes. */
  const show = async (next: Tab) => {
    if (next === wanted.current) return;
    wanted.current = next;
    if (next === "history") {
      const load = (history.current = sessions.get(detail.id));
      await Promise.race([load.catch(() => null), new Promise((done) => window.setTimeout(done, HISTORY_WAIT_MS))]);
      if (wanted.current !== next) return;
    }
    slidePane({ pane: () => panel.current, side: sideOfNext(() => selectedIn([tabs.current])), change: () => setTab(next) });
  };
  if (trace) return <TraceView id={trace} onBack={onCloseTrace} onClose={onClose} onInspect={onInspect} embedded={embedded} />;
  // A loop that is merely alive but idle has nothing to stop.
  const working = detail.active && (detail.status === "running" || detail.status === "needs_approval");
  return (
    <div className={`inspector ${embedded ? "is-embedded" : ""}`}>
      {!embedded && (
        <header className="inspector-head">
          <h3>{t("insp.title")}</h3>
          {working && detail.status === "running" && !detail.last_error && <span className="insp-pulse" title={t("status.running")} />}
          <span className="spacer" />
          <button className="insp-icon" onClick={onClose} aria-label={t("common.close")}>
            <XIcon size={15} />
          </button>
        </header>
      )}
      <Summary detail={detail} working={working} compacting={compacting} onCompact={onCompact} onStop={onStop} onRefreshPrefix={onRefreshPrefix} />
      <div ref={tabs} className="insp-tabs" role="tablist">
        {TABS.map((x) => (
          <button key={x.id} type="button" role="tab" id={`insp-tab-${x.id}`} aria-selected={tab === x.id} className={tab === x.id ? "on" : ""} onClick={() => void show(x.id)}>
            {t(x.label)}
            {x.id === "history" && <span className="insp-count">{detail.history.total_count}</span>}
            {tab === x.id && <motion.span layoutId="inspector-tab-indicator" className="insp-tab-indicator" transition={spring} />}
          </button>
        ))}
      </div>
      <div key={tab} ref={panel} className="insp-panel" role="tabpanel" aria-labelledby={`insp-tab-${tab}`}>
        {tab === "overview" && (
          <div className="insp-scroll insp-overview">
            <Overview detail={detail} onInspect={onInspect} />
          </div>
        )}
        {tab === "history" && <HistoryTab detail={detail} first={history} />}
        {tab === "log" && <LogTab log={log} hooks={hooks} conn={conn} workspaceRoot={detail.lineage.workspace_root} />}
      </div>
    </div>
  );
}

/** Always visible: latency and cache of the last call, and how full the context is. */
function Summary({
  detail,
  working,
  compacting,
  onCompact,
  onStop,
  onRefreshPrefix,
}: {
  detail: SessionDetail;
  working: boolean;
  compacting: boolean;
  onCompact: () => void;
  onStop: () => void;
  onRefreshPrefix?: () => void;
}) {
  const { t, fmt } = useI18n();
  const { usage, context, context_breakdown: breakdown } = detail;
  const [open, setOpen] = useState(false);
  const { cache_read_tokens: cached, prompt_tokens: prompt } = usage.total;
  const last = usage.per_turn[usage.per_turn.length - 1];
  const lastTps = turnTokensPerSec(last);
  return (
    <div className="insp-summary">
      <div className="insp-metrics">
        <div>
          <span>{t("insp.cache")}</span>
          <b>
            {fmt.percent(usage.cache_hit_rate)}
            {last && <small title={t("insp.lastHit")}>{fmt.percent(last.cache_hit_rate)}</small>}
          </b>
        </div>
        <div>
          <span>{t("insp.ttft")}</span>
          <b>{fmt.ms(last?.ttft_ms)}</b>
        </div>
        <div>
          <span>{t("insp.total")}</span>
          <b>{fmt.ms(last?.latency_ms)}</b>
        </div>
        <div title={last?.server_tool_calls ? t("turn.speedServerToolHint") : undefined}>
          <span>{t("insp.speed")}</span>
          <b>
            {lastTps != null ? (
              <>
                {formatTpsNumber(lastTps, fmt.number)}
                <small>t/s</small>
              </>
            ) : (
              "—"
            )}
          </b>
        </div>
      </div>
      <div>
        <div className="insp-bar" title={t("insp.cacheBar", { cached: fmt.number(cached), prompt: fmt.number(prompt) })}>
          <span style={{ width: `${prompt ? (cached / prompt) * 100 : 0}%` }} />
        </div>
        <div className="insp-legend">
          <span>{t("insp.cached", { n: fmt.number(cached) })}</span>
          <span>{t("insp.fresh", { n: fmt.number(prompt - cached) })}</span>
        </div>
      </div>
      <div>
        <div className="insp-context">
          <span className="insp-context-label">{t("debug.context")}</span>
          <span className="insp-context-value">
            {context.tokens != null ? fmt.number(context.tokens) : breakdown ? `≈ ${fmt.number(breakdown.used_tokens)}` : "—"} / {fmt.number(context.max_tokens)}
          </span>
          <span className="spacer" />
          <button className="insp-action" onClick={onCompact} disabled={compacting || detail.status === "halted"} title={t("insp.compactHint")}>
            {compacting ? t("ctx.compacting") : t("insp.compact")}
          </button>
          {onRefreshPrefix && (
            <button className="insp-action" onClick={onRefreshPrefix} disabled={working || detail.status === "halted"} title={t("refresh.hint")} aria-label={t("refresh.action")}>
              <RefreshIcon size={12} />
            </button>
          )}
          {working && (
            <button className="insp-action stop" onClick={onStop} title={t("insp.stopLoop")}>
              {t("insp.stop")}
            </button>
          )}
        </div>
        {breakdown ? (
          <div title={t("debug.compactAt", { at: fmt.number(context.compaction_threshold) })}>
            <ContextBar breakdown={breakdown} threshold={context.compaction_threshold} open={open} onToggle={() => setOpen((v) => !v)} />
          </div>
        ) : (
          context.max_tokens > 0 && (
            <div
              className="insp-bar"
              title={
                context.tokens != null
                  ? `${fmt.number(context.tokens)} / ${fmt.number(context.max_tokens)} (${fmt.percent(context.tokens / context.max_tokens)})`
                  : undefined
              }
            >
              <span style={{ width: `${context.tokens != null ? Math.min(100, (context.tokens / context.max_tokens) * 100) : 0}%` }} />
            </div>
          )
        )}
        {breakdown && (
          <Collapse open={open}>
            <ContextList breakdown={breakdown} running={detail.status === "running"} />
          </Collapse>
        )}
      </div>
    </div>
  );
}
