import type { SessionDetail, TurnUsage } from "../../api/types";
import { useFullDetail } from "../../hooks/useFullDetail";
import { useI18n } from "../../i18n";
import { formatTpsNumber, turnTokensPerSec } from "../../lib/tokensPerSec";
import { AttachedContextSection } from "./InspectorContext";

/** Run state, per-call tokens and cache, and past compactions. */
export function Overview({ detail, onInspect }: { detail: SessionDetail; onInspect: (t: TurnUsage) => void }) {
  const { t, fmt } = useI18n();
  const { usage } = detail;
  const mcp = detail.settings.mcp_servers.map((s) => s.prefix).join(", ");
  return (
    <>
      <section>
        <h4>{t("debug.state")}</h4>
        <dl className="insp-state">
          <div>
            <dt>{t("debug.phase")}</dt>
            <dd title={detail.phase.phase === "halted" ? detail.phase.reason : undefined}>
              {detail.phase.phase}
              {detail.phase.phase === "halted" && ` (${detail.phase.reason})`}
            </dd>
          </div>
          <div>
            <dt>{t("debug.turnsCalls")}</dt>
            <dd>
              {fmt.number(detail.turn)} / {fmt.number(usage.ledger.llm_calls)}
            </dd>
          </div>
          <div>
            <dt>{t("debug.tools")}</dt>
            <dd title={detail.tools.map((x) => x.name).join("\n")}>
              {fmt.number(detail.tools.length)}
              {mcp && ` · MCP: ${mcp}`}
            </dd>
          </div>
          <div>
            <dt>{t("debug.queued")}</dt>
            <dd>{fmt.number(detail.pending_steers)}</dd>
          </div>
        </dl>
      </section>

      <AttachedContextSection detail={detail} />

      {detail.context_breakdown?.project_instructions_meta && (
        <section>
          <h4>{t("ctx.instStateTitle")}</h4>
          <dl className="insp-state">
            <div>
              <dt>{t("ctx.instPrefixCache")}</dt>
              <dd>{t("ctx.instPrefixFrozen")}</dd>
            </div>
            <div>
              <dt>{t("ctx.instNestedLoads")}</dt>
              <dd>
                {t("ctx.instNestedCount", {
                  count: fmt.number(detail.context_breakdown.project_instructions_meta.lazy_count),
                })}
              </dd>
            </div>
          </dl>
        </section>
      )}

      <section>
        <div className="insp-section-head">
          <h4>{t("debug.tokens")}</h4>
          <span title={t("debug.inOut")}>
            {fmt.number(usage.ledger.total_input_tokens)} / {fmt.number(usage.ledger.total_output_tokens)}
          </span>
        </div>
        {usage.total.calls === 0 ? (
          <div className="insp-empty">{t("debug.noCalls")}</div>
        ) : (
          <CallTable detail={detail} onInspect={onInspect} />
        )}
      </section>

      {detail.checkpoints.length > 0 && (
        <section>
          <h4>{t("debug.summary")}</h4>
          <ul className="insp-compactions">
            {detail.checkpoints.map((c) => (
              <li key={c.epoch}>
                <details>
                  <summary>{t("debug.epoch", { epoch: c.epoch, last: c.up_to_seq - 1 })}</summary>
                  <pre className="insp-payload">{c.summary.content.map((p) => (p.kind === "text" ? p.text : "")).join("")}</pre>
                </details>
              </li>
            ))}
          </ul>
        </section>
      )}
    </>
  );
}

/** Every call of the session. A chat holding only a window asks for the rest. */
export function CallTable({ detail, onInspect }: { detail: SessionDetail; onInspect: (t: TurnUsage) => void }) {
  return detail.history.has_more ? <FullCallTable detail={detail} onInspect={onInspect} /> : <Calls calls={detail.usage.per_turn} onInspect={onInspect} />;
}

function FullCallTable({ detail, onInspect }: { detail: SessionDetail; onInspect: (t: TurnUsage) => void }) {
  const full = useFullDetail(detail);
  return (
    <>
      {full.error && <div className="error-text">{full.error}</div>}
      {/* The window's rows until the rest arrives. */}
      <Calls calls={full.data?.usage.per_turn ?? detail.usage.per_turn} onInspect={onInspect} />
    </>
  );
}

function Calls({ calls, onInspect }: { calls: TurnUsage[]; onInspect: (t: TurnUsage) => void }) {
  const { t, fmt } = useI18n();
  return (
    <div className="insp-table-wrap"><table className="insp-table">
      <thead>
        <tr>
          <th>{t("debug.col.turn")}</th>
          <th>{t("debug.col.prompt")}</th>
          <th>{t("debug.col.cached")}</th>
          <th>{t("debug.col.hit")}</th>
          <th>{t("debug.col.out")}</th>
          <th>{t("debug.col.ttft")}</th>
          <th>{t("debug.col.total")}</th>
          <th>{t("debug.col.speed")}</th>
        </tr>
      </thead>
      <tbody>
        {calls.map((x) => {
          const tps = turnTokensPerSec(x);
          return (
            <tr key={x.seq} tabIndex={0} onClick={() => onInspect(x)} onKeyDown={(e) => e.key === "Enter" && onInspect(x)} title={t("debug.inspectTurn")}>
              <td>{x.turn}</td>
              <td title={x.server_tool_calls ? t("debug.serverToolCumulative", { n: x.server_tool_calls }) : undefined}>
                {fmt.number(x.prompt_tokens)}
                {x.server_tool_calls ? <span className="insp-server-steps"> (×{x.server_tool_calls})</span> : null}
              </td>
              <td>{fmt.number(x.cache_read_tokens)}</td>
              <td className={x.cache_hit_rate > 0.5 ? "high" : "low"}>{fmt.percent(x.cache_hit_rate)}</td>
              <td>{fmt.number(x.output_tokens)}</td>
              <td>{fmt.ms(x.ttft_ms)}</td>
              <td>{fmt.ms(x.latency_ms)}</td>
              <td title={x.server_tool_calls ? t("turn.speedServerToolHint") : undefined}>
                {tps != null ? formatTpsNumber(tps, fmt.number) : "—"}
              </td>
            </tr>
          );
        })}
      </tbody>
    </table></div>
  );
}
