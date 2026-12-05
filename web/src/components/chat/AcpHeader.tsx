import type { AcpSessionView } from "../../api/acp";
import { BotIcon, LayersIcon } from "../../brand/Icons";
import { navigate } from "../../hooks/useHashRoute";
import { useT } from "../../i18n";
import { SegmentedControl, Select } from "../ui";
import { AcpHeaderOptions, splitAcpConfig, type AcpConfigChange } from "./AcpConfig";

/**
 * "ACP · Claude Code", a mode switcher when the agent advertises modes, and the agent's other
 * config options (#118). An agent offering a `mode` config option has it shown instead of modes.
 */
export function AcpHeader({
  acp,
  compact,
  onMode,
  onConfig,
}: {
  acp: AcpSessionView;
  compact?: boolean;
  onMode: (mode: string) => void;
  onConfig: AcpConfigChange;
}) {
  const t = useT();
  const name = acp.agent_name;
  const { rest, hasModeOption } = splitAcpConfig(acp);
  const modes = hasModeOption ? [] : (acp.modes ?? []);
  const current = acp.mode ?? undefined;
  return (
    <span className="acp-header">
      <button
        type="button"
        className={`acp-badge ${name ? "" : "gone"}`}
        title={[name ? t("acp.badge", { name }) : t("acp.agentGone"), acp.transport, acp.connected ? t("acp.connected") : t("acp.idle"), acp.usage?.cost ? `${acp.usage.cost.amount.toFixed(2)} ${acp.usage.cost.currency}` : null].filter(Boolean).join(" · ")}
        onClick={() => acp.agent_id && navigate("acp", acp.agent_id)}
      >
        <BotIcon size={12} />
        {!compact && (name ? t("acp.badge", { name }) : t("acp.agentGone"))}
        <span className={`acp-conn ${acp.connected ? "on" : ""}`} />
      </button>
      {modes.length > 0 &&
        (modes.length <= 2 && !compact ? (
          <SegmentedControl<string>
            size="sm"
            className="acp-modes"
            ariaLabel={t("acp.mode")}
            value={current ?? modes[0].id}
            onChange={(v) => v !== current && onMode(v)}
            options={modes.map((m) => ({ value: m.id, label: m.name }))}
          />
        ) : (
          <Select<string>
            variant="tool"
            className={`acp-modes ${compact ? "icon-only" : ""}`}
            icon={<LayersIcon size={12} />}
            ariaLabel={t("acp.mode")}
            title={[t("acp.mode"), compact && modes.find((m) => m.id === current)?.name].filter(Boolean).join(" · ")}
            value={current ?? null}
            onChange={(v) => v !== current && onMode(v)}
            options={modes.map((m) => ({ value: m.id, label: m.name, description: m.description ?? undefined }))}
          />
        ))}
      <AcpHeaderOptions options={rest} compact={compact} onConfig={onConfig} />
    </span>
  );
}
