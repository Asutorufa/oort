import { useState } from "react";
import type { AcpConfigOption, AcpSessionView } from "../../api/acp";
import { BotIcon, LayersIcon, SettingsIcon } from "../../brand/Icons";
import { useT, type T } from "../../i18n";
import { Select } from "../ui";
import { AcpQuotaPill } from "./AcpQuotaPill";
import type { Saving } from "../../hooks/usePendingPick";
import { ModelMenu, type ModelLevels } from "./ModelMenu";

export type AcpConfigChange = (id: string, value: string | boolean) => Saving;
type SelectOption = Extract<AcpConfigOption, { type: "select" }>;

const isSelect = (o: AcpConfigOption): o is SelectOption => o.type === "select";

/**
 * Splits ACP config options into composer controls (model, thought_level) and the rest
 * (modes, toggles, agent-specific selects).
 */
export function splitAcpConfigOptions(all: AcpConfigOption[] = []) {
  const model =
    all.find((o): o is SelectOption => o.category === "model" && isSelect(o)) ??
    all.find((o): o is SelectOption => o.id === "model" && isSelect(o));
  const thinking =
    all.find((o): o is SelectOption => o.category === "thought_level" && isSelect(o)) ??
    all.find(
      (o): o is SelectOption =>
        (o.id === "thought_level" || o.id === "reasoning_effort" || o.id === "effort") && isSelect(o),
    );
  const rest = all.filter((o) => o !== model && o !== thinking);
  return { model, thinking, rest, hasModeOption: rest.some((o) => o.category === "mode") };
}

/**
 * The agent's config options (#118), split by where they show: the model and thought-level
 * selectors in the composer, everything else (modes, toggles, agent-specific selects) in the header.
 */
export function splitAcpConfig(acp: AcpSessionView) {
  return splitAcpConfigOptions(acp.config_options);
}

function choices(o: SelectOption) {
  return o.options.map((c) => ({
    value: c.value,
    label: c.name,
    description: [c.group, c.description].filter(Boolean).join(" · ") || undefined,
  }));
}

/** An agent's model and thought level, for the composer's model menu. `values` are choices made before the chat starts. */
export function agentMenu(t: T, options: AcpConfigOption[] | undefined, onConfig: AcpConfigChange, values: Record<string, string | boolean> = {}, defaultModel?: string | null) {
  const { model, thinking } = splitAcpConfigOptions(options);
  const pickValue = (opt: SelectOption, fallback?: string | null) => {
    const has = (v: unknown) => opt.options.some((c) => c.value === v);
    const saved = values[opt.id];
    return typeof saved === "string" && has(saved) ? saved : fallback && has(fallback) ? fallback : opt.current_value;
  };
  const value = model && pickValue(model, defaultModel);
  const level = thinking && pickValue(thinking);
  const levels: ModelLevels | undefined = thinking && {
    label: t("reasoning.label"),
    value: level ?? "",
    options: thinking.options.map((c) => ({ value: c.value, label: c.name, title: c.description ?? undefined })),
    onChange: (v) => (v !== level ? onConfig(thinking.id, v) : undefined),
    badge: thinking.options.find((c) => c.value === level)?.name ?? level,
  };
  return {
    items: model ? choices(model) : [],
    value,
    /** The model's name. */
    current: model && (model.options.find((c) => c.value === value)?.name ?? value),
    onPick: (v: string) => (model ? onConfig(model.id, v) : undefined),
    levels,
  };
}

/** Composer controls of an ACP session: quota, and the model menu or the agent pill. */
export function AcpDockControls({ acp, onConfig }: { acp: AcpSessionView; onConfig: AcpConfigChange }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const menu = agentMenu(t, acp.config_options, onConfig);
  const agent = acp.agent_name ?? "ACP";
  const offline = acp.connected ? "" : ` · ${t("acp.config.offline")}`;
  return (
    <>
      <AcpQuotaPill limits={acp.rate_limits} />
      {menu.items.length > 0 || menu.levels ? (
        <ModelMenu
          open={open}
          onOpen={setOpen}
          icon={<BotIcon size={14} />}
          label={menu.current || agent}
          title={t("acp.config.model", { agent }) + offline}
          heading={agent}
          items={menu.items}
          value={menu.value}
          onPick={menu.onPick}
          note={menu.items.length ? undefined : t("picker.agentModel")}
          levels={menu.levels}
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
