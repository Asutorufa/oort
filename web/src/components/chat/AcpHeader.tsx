import type { AcpSessionView } from "../../api/acp";
import { LayersIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { SegmentedControl, Select } from "../ui";
import { AcpHeaderOptions, splitAcpConfig, type AcpConfigChange } from "./AcpConfig";

/** Connected (ok), idle (muted) or gone (muted, struck through): the agent icon carries the state. */
export function acpAgentState(acp: AcpSessionView): "on" | "idle" | "gone" {
  return !acp.agent_name ? "gone" : acp.connected ? "on" : "idle";
}

/**
 * The agent's mode switcher, when it advertises modes, and its other config options (#118). An
 * agent offering a `mode` config option has it shown instead of modes. The thought level and model
 * live in the composer. For the phone sheet; `SessionEnvPopover` gives each a row.
 */
export function AcpModeControls({ acp, onMode, onConfig }: { acp: AcpSessionView; onMode: (mode: string) => void; onConfig: AcpConfigChange }) {
  const t = useT();
  const { rest, hasModeOption } = splitAcpConfig(acp);
  const modes = hasModeOption ? [] : (acp.modes ?? []);
  const current = acp.mode ?? undefined;
  return (
    <>
      {modes.length > 0 &&
        (modes.length <= 2 ? (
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
            className="acp-modes"
            icon={<LayersIcon size={12} />}
            ariaLabel={t("acp.mode")}
            title={t("acp.mode")}
            value={current ?? null}
            onChange={(v) => v !== current && onMode(v)}
            options={modes.map((m) => ({ value: m.id, label: m.name, description: m.description ?? undefined }))}
          />
        ))}
      <AcpHeaderOptions options={rest} onConfig={onConfig} />
    </>
  );
}

/** Whether {@link AcpModeControls} renders anything. */
export function acpHasModeControls(acp: AcpSessionView): boolean {
  const { rest, hasModeOption } = splitAcpConfig(acp);
  return rest.length > 0 || (!hasModeOption && (acp.modes?.length ?? 0) > 0);
}
