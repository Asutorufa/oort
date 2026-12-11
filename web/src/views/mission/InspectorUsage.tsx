import { sessions } from "../../api";
import type { MissionSessionCard } from "../../api/missionControl";
import type { ApprovalPolicy, SessionDetail } from "../../api/types";
import { Select } from "../../components/ui/Select";
import { useT } from "../../i18n";
import { formatCost } from "../../lib/missionBoard";
import { useAction } from "./MissionCard";

const POLICIES: ApprovalPolicy[] = ["auto_readonly", "always_ask", "auto_all"];
const fmt = (n: number) => n.toLocaleString();

/** Usage & Policy: context, cache, tokens, cost, the approval policy and the agent process. */
export function InspectorUsage({
  c,
  detail,
  onError,
  reload,
}: {
  c: MissionSessionCard;
  detail: SessionDetail | null;
  onError: (m: string) => void;
  reload: () => void;
}) {
  const t = useT();
  const { busy, run } = useAction(onError);
  if (!detail) return <div className="mc-tab-body"><p className="mc-muted">{t("mc.drawer.loading")}</p></div>;
  const ctx = detail.context;
  const used = ctx.tokens ?? 0;
  const pct = ctx.max_tokens > 0 ? Math.min(100, Math.round((used / ctx.max_tokens) * 100)) : 0;
  const ledger = detail.usage.ledger;
  const cost = formatCost(c.metrics.cost_usd) ?? "$0.00";

  return (
    <div className="mc-tab-body">
      <dl className="mc-stats">
        <div>
          <dt>{t("mc.drawer.context")}</dt>
          <dd className="mono">{pct}%</dd>
          <div className="mc-progress" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}>
            <span style={{ width: `${pct}%` }} />
          </div>
          <small className="mc-muted">{t("mc.drawer.contextOf", { used: fmt(used), max: fmt(ctx.max_tokens) })}</small>
        </div>
        <div>
          <dt>{t("mc.drawer.cacheHit")}</dt>
          <dd className="mono">{Math.round(detail.usage.cache_hit_rate * 100)}%</dd>
        </div>
        <div>
          <dt>{t("mc.drawer.tokens")}</dt>
          <dd className="mono">
            {fmt(ledger.total_input_tokens)} / {fmt(ledger.total_output_tokens)}
          </dd>
        </div>
        <div>
          <dt>{t("mc.drawer.cost")}</dt>
          <dd className="mono">{cost}</dd>
        </div>
      </dl>

      <section className="mc-section">
        <h4>{t("mc.drawer.policy")}</h4>
        <Select<ApprovalPolicy>
          value={c.approval_policy}
          disabled={busy}
          ariaLabel={t("mc.drawer.policy")}
          options={POLICIES.map((p) => ({ value: p, label: t(`mc.policy.${p}`) }))}
          onChange={(p) =>
            run(async () => {
              await sessions.patch(c.session_id, { approval_policy: p });
              reload();
            })
          }
        />
      </section>

      {c.protocol !== "native" && (
        <section className="mc-section">
          <h4>{t("mc.drawer.process")}</h4>
          <div className="mc-card-row">
            <span className="mc-activity mono">
              <span className={`mc-dot ${c.process_alive ? "ok" : ""}`} />
              {c.process_alive ? t("mc.drawer.processAlive") : t("mc.drawer.processStopped")}
            </span>
            {c.process_alive && (
              <button type="button" className="small" disabled={busy} onClick={() => run(() => sessions.disconnectAcp(c.session_id))}>
                {t("mc.action.stopAcp")}
              </button>
            )}
          </div>
        </section>
      )}
    </div>
  );
}
