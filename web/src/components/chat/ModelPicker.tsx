import { motion, useReducedMotion } from "motion/react";
import { useEffect, useId, useState, type ReactNode } from "react";
import { capabilityBadges, transportLabel, type AcpAgent } from "../../api/acp";
import { type Provider, type ReasoningEffort } from "../../api/types";
import { BotIcon, SettingsIcon } from "../../brand/Icons";
import { ProviderIcon } from "../../brand/ProviderIcon";
import { navigate } from "../../hooks/useHashRoute";
import { useModelInfo, useReasoning } from "../../hooks/useModelInfo";
import type { Saving } from "../../hooks/usePendingPick";
import { useT } from "../../i18n";
import { modelList } from "../../lib/modelList";
import { unfold } from "../../lib/motion";
import { protocolBadgeLabel } from "../../lib/sessionGoal";
import { agentMenu, type AcpConfigChange } from "./AcpConfig";
import { ModelMenu, type ModelLevels } from "./ModelMenu";

/** What the picker shows of a provider; a chat knows its own even when it was deleted since. */
export type PickedProvider = Pick<Provider, "id" | "name" | "default_model"> & { kind?: string; vendor?: string };

const vendorOf = (p: PickedProvider) => (p.kind === "mock" ? "mock" : p.vendor);

/** External ACP agents (#118) offered beside the providers (new chats only). */
export interface PickedAgents {
  list: AcpAgent[];
  current: AcpAgent | null;
  onPick: (id: string | null) => void;
  /** The current agent's options, changed before the chat starts. */
  values: Record<string, string | boolean>;
  onConfig: AcpConfigChange;
}

/** A provider or agent to take models from; the mark of the chosen one glides to the next. */
function SourceButton({ on, group, title, onPick, children }: { on: boolean; group: string; title: string; onPick: () => void; children: ReactNode }) {
  const reduced = useReducedMotion();
  return (
    <button type="button" className={`model-source ${on ? "on" : ""}`} aria-pressed={on} title={title} onClick={() => !on && onPick()}>
      {on && <motion.span className="model-source-mark" layoutId={`source-${group}`} transition={reduced ? { duration: 0 } : unfold} />}
      {children}
    </button>
  );
}

/** Provider or external agent, model and thinking level, in one control. */
export function ModelPicker({ provider, providers = [], onProvider, model, onModel, reasoning, effectiveReasoning, onReasoning, agents }: {
  provider: PickedProvider | undefined;
  /** Offered to switch to, with `onProvider`; without, the provider is fixed. */
  providers?: Provider[];
  onProvider?: (id: string) => void;
  model: string;
  /** A promise shows it as being saved until then. */
  onModel: (m: string) => Saving;
  reasoning: ReasoningEffort;
  /** What `default` currently resolves to. */
  effectiveReasoning?: ReasoningEffort;
  onReasoning: (r: ReasoningEffort) => Saving;
  agents?: PickedAgents;
}) {
  const t = useT();
  const group = useId();
  const [open, setOpen] = useState(false);
  /** The last list asked for, and whose it is. */
  const [fetched, setFetched] = useState<{ id: string; models: string[] | "failed" } | null>(null);
  const agent = agents?.current ?? null;
  const providerId = agent ? undefined : provider?.id;

  useEffect(() => {
    if (!open || !providerId) return;
    let live = true;
    modelList(providerId).then(
      (m) => live && setFetched({ id: providerId, models: m }),
      () => live && setFetched({ id: providerId, models: "failed" }),
    );
    return () => {
      live = false;
    };
  }, [open, providerId]);

  const info = useModelInfo(providerId, model);
  const level = useReasoning(info, reasoning);
  const effective = useReasoning(info, effectiveReasoning ?? "default");

  const models = fetched && fetched.id === providerId ? fetched.models : undefined;
  const agentList = agents?.list ?? [];
  const side = onProvider && (providers.length > 1 || agentList.length > 0) && (
    <>
      <div className="pop-section-head">{t("picker.provider")}</div>
      {providers.map((p) => {
        const on = !agent && p.id === provider?.id;
        return (
          <SourceButton key={p.id} on={on} group={group} title={p.name} onPick={() => onProvider(p.id)}>
            <ProviderIcon vendor={vendorOf(p)} size={14} />
            <span>{p.name}</span>
          </SourceButton>
        );
      })}
      {agents && agentList.length > 0 && (
        <>
          <div className="pop-section-head">{t("acp.picker.external")}</div>
          {agentList.map((a) => {
            const on = a.id === agent?.id;
            const about = [protocolBadgeLabel(a.options.protocol), transportLabel(a.transport), ...capabilityBadges(a.probe)].join(" · ");
            return (
              <SourceButton key={a.id} on={on} group={group} title={`${a.name} · ${about}`} onPick={() => agents.onPick(a.id)}>
                <span className="model-source-agent">
                  <BotIcon size={14} />
                  <span className={`ssh-dot ${!a.probe ? "idle" : a.probe.ok ? "ok" : "error"}`} />
                </span>
                <span>{a.name}</span>
              </SourceButton>
            );
          })}
          <button
            type="button"
            className="model-source manage"
            title={t("acp.picker.manage")}
            onClick={() => {
              setOpen(false);
              navigate("acp");
            }}
          >
            <SettingsIcon size={14} />
            <span>{t("acp.picker.manage")}</span>
          </button>
        </>
      )}
    </>
  );

  if (agents && agent) {
    const menu = agentMenu(t, agent.probe?.config_options, agents.onConfig, agents.values, agent.options.default_model);
    return (
      <ModelMenu
        open={open}
        onOpen={setOpen}
        icon={<BotIcon size={14} />}
        label={[agent.name, menu.current].filter(Boolean).join(" · ")}
        title={t("acp.badge", { name: agent.name })}
        side={side || undefined}
        source={agent.id}
        heading={agent.name}
        items={menu.items}
        value={menu.value}
        onPick={menu.onPick}
        note={menu.items.length ? t("acp.picker.hint") : `${t("picker.agentModel")} ${t("acp.picker.hint")}`}
        levels={menu.levels}
      />
    );
  }

  const base = provider?.default_model ?? "";
  const names = provider ? [...new Set([base, model, ...(Array.isArray(models) ? models : [])].filter(Boolean))] : [];
  const levels: ModelLevels = {
    label: t("reasoning.label"),
    value: level.value,
    options: level.options,
    onChange: (v) => onReasoning(v as ReasoningEffort),
    badge: level.value !== "default" ? level.label : undefined,
    note: level.note ?? (reasoning === "default" && effective.value !== "default" ? t("reasoning.pillDefault", { level: effective.label }) : undefined),
  };
  return (
    <ModelMenu
      open={open}
      onOpen={setOpen}
      icon={provider ? <ProviderIcon vendor={vendorOf(provider)} size={14} /> : <span className="picker-dot" />}
      label={model || t("picker.choose")}
      title={[provider?.name, model, levels.badge && t("reasoning.pill", { level: levels.badge })].filter(Boolean).join(" · ") || t("picker.choose")}
      side={side || undefined}
      source={provider?.id}
      heading={provider?.name}
      loading={open && !!providerId && !models}
      items={names.map((m) => ({ value: m, label: m, tag: m === base ? t("picker.defaultTag") : undefined }))}
      value={model}
      onPick={onModel}
      custom={!!provider}
      note={models === "failed" ? t("composer.modelListFailed") : undefined}
      levels={provider && !level.fixed ? levels : undefined}
    />
  );
}
