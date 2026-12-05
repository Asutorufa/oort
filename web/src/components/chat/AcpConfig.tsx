import type { AcpConfigOption, AcpSessionView } from "../../api/acp";
import { BotIcon, BrainIcon, LayersIcon, SettingsIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { Select } from "../ui";

export type AcpConfigChange = (id: string, value: string | boolean) => void;
type SelectOption = Extract<AcpConfigOption, { type: "select" }>;

const isSelect = (o: AcpConfigOption): o is SelectOption => o.type === "select";

/**
 * The agent's config options (#118), split by where they show: the model and thought-level
 * selectors in the composer, everything else (modes, toggles, agent-specific selects) in the header.
 */
export function splitAcpConfig(acp: AcpSessionView) {
  const all = acp.config_options ?? [];
  const model = all.find((o): o is SelectOption => o.category === "model" && isSelect(o));
  const thinking = all.find((o): o is SelectOption => o.category === "thought_level" && isSelect(o));
  const rest = all.filter((o) => o !== model && o !== thinking);
  return { model, thinking, rest, hasModeOption: rest.some((o) => o.category === "mode") };
}

function choices(o: SelectOption) {
  return o.options.map((c) => ({
    value: c.value,
    label: c.name,
    description: [c.group, c.description].filter(Boolean).join(" · ") || undefined,
  }));
}

/** Composer controls of an ACP session: thought level and model, or the agent pill. */
export function AcpDockControls({ acp, onConfig }: { acp: AcpSessionView; onConfig: AcpConfigChange }) {
  const t = useT();
  const { model, thinking } = splitAcpConfig(acp);
  const agent = acp.agent_name ?? "ACP";
  const offline = acp.connected ? "" : ` · ${t("acp.config.offline")}`;
  return (
    <>
      {thinking && (
        <Select<string>
          variant="tool"
          placement="top"
          className="on"
          ariaLabel={thinking.name}
          title={t("acp.config.thinking", { agent }) + offline}
          icon={<BrainIcon size={14} />}
          value={thinking.current_value}
          onChange={(v) => v !== thinking.current_value && onConfig(thinking.id, v)}
          renderValue={(o) => t("reasoning.pill", { level: o ? String(o.label) : thinking.current_value })}
          options={choices(thinking)}
        />
      )}
      {model ? (
        <Select<string>
          variant="tool"
          placement="top"
          align="end"
          className="dock-model-pick acp-model-pick"
          menuClassName="model-menu"
          ariaLabel={model.name}
          title={t("acp.config.model", { agent }) + offline}
          icon={<BotIcon size={14} />}
          value={model.current_value}
          onChange={(v) => v !== model.current_value && onConfig(model.id, v)}
          options={choices(model)}
        />
      ) : (
        <span className="dock-model acp-dock-pill" title={acp.acp_session_id ?? undefined}>
          <BotIcon size={14} />
          {acp.acp_session_id ? t("acp.composer", { name: agent, sid: acp.acp_session_id.slice(0, 12) }) : t("acp.badge", { name: agent })}
        </span>
      )}
    </>
  );
}

/** Header controls for the remaining options: a select, or a toggle for boolean options. */
export function AcpHeaderOptions({ options, compact, onConfig }: { options: AcpConfigOption[]; compact?: boolean; onConfig: AcpConfigChange }) {
  return (
    <>
      {options.map((o) =>
        isSelect(o) ? (
          <Select<string>
            key={o.id}
            variant="tool"
            className={`acp-modes ${compact ? "icon-only" : ""}`}
            icon={o.category === "mode" ? <LayersIcon size={12} /> : <SettingsIcon size={12} />}
            ariaLabel={o.name}
            title={[o.name, compact && o.options.find((c) => c.value === o.current_value)?.name, o.description].filter(Boolean).join(" · ")}
            value={o.current_value}
            onChange={(v) => v !== o.current_value && onConfig(o.id, v)}
            options={choices(o)}
          />
        ) : (
          <button
            key={o.id}
            type="button"
            className={`acp-toggle ${o.current_value ? "on" : ""}`}
            aria-pressed={o.current_value}
            title={o.description ?? o.name}
            onClick={() => onConfig(o.id, !o.current_value)}
          >
            {o.name}
          </button>
        ),
      )}
    </>
  );
}
