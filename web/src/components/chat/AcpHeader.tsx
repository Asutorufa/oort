import type { AcpSessionView } from "../../api/acp";
import { BotIcon, LayersIcon, Spinner, StopIcon } from "../../brand/Icons";
import { navigate } from "../../hooks/useHashRoute";
import { useT } from "../../i18n";
import { SegmentedControl, Select } from "../ui";
import { AcpHeaderOptions, splitAcpConfig, type AcpConfigChange } from "./AcpConfig";

/** Connected (ok), idle (muted) or gone (muted, struck through): the agent icon carries the state. */
export function acpAgentState(acp: AcpSessionView): "on" | "idle" | "gone" {
  return !acp.agent_name ? "gone" : acp.connected ? "on" : "idle";
}

/** `ACP · Claude Code` in the header's context row (#118); opens the agent's settings. */
export function AcpAgentBadge({
  acp,
  onDisconnect,
  disconnecting,
}: {
  acp: AcpSessionView;
  onDisconnect?: () => void;
  disconnecting?: boolean;
}) {
  const t = useT();
  const name = acp.agent_name;
  const state = acpAgentState(acp);
  const stateText = state === "gone" ? t("acp.agentGone") : t(state === "on" ? "acp.connected" : "acp.idle");
  const badge = (
    <button
      type="button"
      className={`ctx-item acp-agent ${state}`}
      title={[name ? t("acp.badge", { name }) : null, acp.transport, stateText, acp.usage?.cost ? `${acp.usage.cost.amount.toFixed(2)} ${acp.usage.cost.currency}` : null].filter(Boolean).join(" · ")}
      aria-label={`${name ? t("acp.badge", { name }) : t("acp.agentGone")} (${stateText})`}
      onClick={() => acp.agent_id && navigate("acp", acp.agent_id)}
    >
      <BotIcon size={13} />
      <span>{name ? t("acp.badge", { name }) : t("acp.agentGone")}</span>
    </button>
  );
  if (!acp.connected || !onDisconnect) return badge;
  return (
    <span className="ctx-group">
      {badge}
      <button
        type="button"
        className="ctx-item acp-stop-btn"
        disabled={disconnecting}
        title={t("acp.stopProcessTitle")}
        aria-label={t("acp.stopProcess")}
        onClick={onDisconnect}
      >
        {disconnecting ? <Spinner size={11} /> : <StopIcon size={11} />}
      </button>
    </span>
  );
}

/**
 * The agent's mode switcher, when it advertises modes, and its other config options (#118). An
 * agent offering a `mode` config option has it shown instead of modes. The thought level and model
 * live in the composer.
 */
export function AcpModeControls({ acp, compact, onMode, onConfig }: { acp: AcpSessionView; compact?: boolean; onMode: (mode: string) => void; onConfig: AcpConfigChange }) {
  const t = useT();
  const { rest, hasModeOption } = splitAcpConfig(acp);
  const modes = hasModeOption ? [] : (acp.modes ?? []);
  const current = acp.mode ?? undefined;
  return (
    <>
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
    </>
  );
}

/** Whether {@link AcpModeControls} renders anything. */
export function acpHasModeControls(acp: AcpSessionView): boolean {
  const { rest, hasModeOption } = splitAcpConfig(acp);
  return rest.length > 0 || (!hasModeOption && (acp.modes?.length ?? 0) > 0);
}
