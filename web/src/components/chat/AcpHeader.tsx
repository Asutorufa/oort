import type { AcpSessionView } from "../../api/acp";
import { BotIcon } from "../../brand/Icons";
import { navigate } from "../../hooks/useHashRoute";
import { useT } from "../../i18n";
import { SegmentedControl, Select } from "../ui";

/** "ACP · Claude Code" and, when the agent advertises modes, a mode switcher (#118). */
export function AcpHeader({ acp, compact, onMode }: { acp: AcpSessionView; compact?: boolean; onMode: (mode: string) => void }) {
  const t = useT();
  const name = acp.agent_name;
  const modes = acp.modes ?? [];
  const current = acp.mode ?? undefined;
  return (
    <span className="acp-header">
      <button
        type="button"
        className={`acp-badge ${name ? "" : "gone"}`}
        title={[name ? t("acp.badge", { name }) : t("acp.agentGone"), acp.transport, acp.connected ? t("acp.connected") : t("acp.idle")].filter(Boolean).join(" · ")}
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
            className="acp-modes"
            ariaLabel={t("acp.mode")}
            title={t("acp.mode")}
            value={current ?? null}
            onChange={(v) => v !== current && onMode(v)}
            options={modes.map((m) => ({ value: m.id, label: m.name, description: m.description ?? undefined }))}
          />
        ))}
    </span>
  );
}
