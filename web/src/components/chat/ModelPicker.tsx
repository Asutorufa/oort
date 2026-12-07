import { useCallback, useEffect, useRef, useState } from "react";
import { capabilityBadges, transportLabel, type AcpAgent } from "../../api/acp";
import type { Provider } from "../../api/types";
import { BotIcon, CheckIcon, ChevronDown } from "../../brand/Icons";
import { ProviderIcon } from "../../brand/ProviderIcon";
import { navigate } from "../../hooks/useHashRoute";
import { useT } from "../../i18n";
import { modelList } from "../../lib/modelList";
import { Popover } from "../ui";

const vendorOf = (p: Provider) => (p.kind === "mock" ? "mock" : p.vendor);

/** Native model selector pill matching the ACP model picker, with filter & custom model input. */
function NativeModelPicker({
  provider,
  model,
  onModel,
}: {
  provider: Provider;
  model: string;
  onModel: (m: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const [models, setModels] = useState<string[] | "failed">([]);
  const [query, setQuery] = useState("");
  const trigger = useRef<HTMLButtonElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const close = useCallback(() => setOpen(false), []);
  const t = useT();
  const providerId = provider.id;
  const vendor = vendorOf(provider);
  const shownModel = model.trim() || provider.default_model || "";

  useEffect(() => {
    if (!open) return;
    setQuery("");
    requestAnimationFrame(() => inputRef.current?.focus());
    let live = true;
    setModels([]);
    modelList(providerId).then(
      (m) => live && setModels(m),
      () => live && setModels("failed"),
    );
    return () => {
      live = false;
    };
  }, [open, providerId]);

  const fetched = models === "failed" ? [] : models;
  const allModels = [
    ...new Set([provider.default_model, shownModel, ...fetched].filter((m): m is string => Boolean(m))),
  ];
  const trimmed = query.trim();
  const q = trimmed.toLowerCase();
  const filtered = q ? allModels.filter((m) => m.toLowerCase().includes(q)) : allModels;
  const exactMatch = allModels.some((m) => m === trimmed);

  const pick = (name: string) => {
    const clean = name.trim();
    if (!clean) return;
    onModel(clean === provider.default_model ? "" : clean);
    setOpen(false);
  };

  return (
    <>
      <button
        ref={trigger}
        type="button"
        className={`select-trigger tool dock-model-pick acp-model-pick ${open ? "open" : ""}`}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={t("picker.model")}
        title={[provider.name, shownModel].filter(Boolean).join(" · ") || t("picker.modelName")}
        onClick={() => setOpen(!open)}
      >
        <span className="select-icon">
          <ProviderIcon vendor={vendor} size={14} />
        </span>
        <span className={`select-value ${shownModel ? "" : "placeholder"}`}>
          {shownModel || t("picker.modelName")}
        </span>
        <span className="select-chev">
          <ChevronDown size={12} />
        </span>
      </button>
      <Popover
        anchor={trigger}
        open={open}
        onClose={close}
        placement="top"
        align="end"
        role="dialog"
        className="menu-pop model-menu native-model-pop"
      >
        <input
          ref={inputRef}
          className="native-model-filter"
          value={query}
          placeholder={t("picker.customModelPlaceholder")}
          aria-label={t("picker.customModelPlaceholder")}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.nativeEvent.isComposing) {
              e.preventDefault();
              if (trimmed) {
                const match =
                  filtered.length === 1 && filtered[0].toLowerCase() === q ? filtered[0] : trimmed;
                pick(exactMatch ? trimmed : match);
              } else if (filtered[0]) {
                pick(filtered[0]);
              }
            }
          }}
        />
        <div className="menu-list" role="listbox" aria-label={t("picker.model")}>
          {trimmed && !exactMatch && (
            <button
              type="button"
              role="option"
              aria-selected={false}
              className="menu-item"
              onClick={() => pick(trimmed)}
            >
              <span className="menu-item-icon">
                <ProviderIcon vendor={vendor} size={14} />
              </span>
              <span className="menu-item-text">
                <span className="menu-item-label">
                  <span className="mono">{trimmed}</span>
                </span>
                <span className="menu-item-desc">{t("picker.useCustomModel")}</span>
              </span>
              <span className="menu-item-check" />
            </button>
          )}
          {filtered.map((m) => {
            const selected = m === shownModel;
            return (
              <button
                key={m}
                type="button"
                role="option"
                aria-selected={selected}
                className={`menu-item ${selected ? "selected" : ""}`}
                onClick={() => pick(m)}
              >
                <span className="menu-item-icon">
                  <ProviderIcon vendor={vendor} size={14} />
                </span>
                <span className="menu-item-text">
                  <span className="menu-item-label">
                    <span className="mono">{m}</span>
                  </span>
                  {m === provider.default_model && (
                    <span className="menu-item-desc">{t("picker.defaultTag")}</span>
                  )}
                </span>
                <span className="menu-item-check">{selected && <CheckIcon size={14} stroke={2} />}</span>
              </button>
            );
          })}
        </div>
        {models === "failed" && <div className="picker-label">{t("composer.modelListFailed")}</div>}
      </Popover>
    </>
  );
}

/** Composer controls for choosing the native model + provider or an external ACP agent. */
export function ModelPicker({
  providers,
  provider,
  model,
  onProvider,
  onModel,
  acpAgents,
  acpAgentId,
  onAcpAgent,
}: {
  providers: Provider[];
  provider: Provider | undefined;
  model: string;
  onProvider: (id: string) => void;
  onModel: (m: string) => void;
  /** External ACP agents (#118) offered next to the native providers (new chats only). */
  acpAgents?: AcpAgent[];
  acpAgentId?: string | null;
  onAcpAgent?: (id: string | null) => void;
}) {
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const close = useCallback(() => setOpen(false), []);
  const t = useT();
  const [filter, setFilter] = useState("");
  const agents = (acpAgents ?? []).filter((a) => a.enabled);
  const agent = agents.find((a) => a.id === acpAgentId);
  const hybrid = !!onAcpAgent && agents.length > 0;
  const q = filter.trim().toLowerCase();
  const shownProviders = q ? providers.filter((p) => `${p.name} ${p.default_model}`.toLowerCase().includes(q)) : providers;
  const shownAgents = q ? agents.filter((a) => `${a.name} ${transportLabel(a.transport)}`.toLowerCase().includes(q)) : agents;

  return (
    <>
      {!agent && provider && (
        <NativeModelPicker provider={provider} model={model} onModel={onModel} />
      )}
      <button
        ref={button}
        type="button"
        className="tool-btn model-btn"
        title={agent ? t("acp.badge", { name: agent.name }) : provider?.name || t("picker.choose")}
        onClick={() => setOpen(!open)}
        aria-haspopup="dialog"
        aria-expanded={open}
      >
        {agent ? <BotIcon size={14} /> : provider ? <ProviderIcon vendor={vendorOf(provider)} size={14} /> : <span className="picker-dot" />}
        <span className="model-btn-name">{agent ? t("acp.badge", { name: agent.name }) : provider?.name || t("picker.choose")}</span>
        <ChevronDown size={12} />
      </button>
      <Popover anchor={button} open={open} onClose={close} placement="top" align="end" role="dialog" className="picker-pop">
        {hybrid && (
          <input className="acp-pick-filter" value={filter} placeholder={t("acp.picker.filter")} onChange={(e) => setFilter(e.target.value)} />
        )}
        <div className="picker-label">{hybrid ? t("acp.picker.native") : t("picker.provider")}</div>
        <ul>
          {shownProviders.map((p) => (
            <li key={p.id}>
              <button
                className={`picker-item ${!agent && p.id === provider?.id ? "on" : ""}`}
                onClick={() => {
                  onAcpAgent?.(null);
                  onProvider(p.id);
                  onModel("");
                  setOpen(false);
                }}
              >
                <span className="picker-logo">
                  <ProviderIcon vendor={vendorOf(p)} />
                </span>
                <span className="picker-name">{p.name}</span>
                <span className="muted">{p.default_model || p.kind}</span>
                {!agent && p.id === provider?.id && <span className="check-mark">✓</span>}
              </button>
            </li>
          ))}
        </ul>
        {hybrid && (
          <>
            <div className="picker-label">{t("acp.picker.external")}</div>
            <ul>
              {shownAgents.map((a) => (
                <li key={a.id}>
                  <button
                    className={`picker-item acp-pick ${a.id === agent?.id ? "on" : ""}`}
                    onClick={() => {
                      onAcpAgent?.(a.id);
                      setOpen(false);
                    }}
                  >
                    <span className="picker-logo">
                      <BotIcon size={16} />
                    </span>
                    <span className="acp-pick-text">
                      <span className="picker-name">{t("acp.badge", { name: a.name })}</span>
                      <span className="acp-pick-meta mono">{transportLabel(a.transport)}</span>
                      {capabilityBadges(a.probe).length > 0 && (
                        <span className="acp-badges">
                          {capabilityBadges(a.probe).map((b) => (
                            <span key={b} className="acp-cap">
                              {b}
                            </span>
                          ))}
                        </span>
                      )}
                    </span>
                    {a.id === agent?.id && <span className="check-mark">✓</span>}
                  </button>
                </li>
              ))}
            </ul>
            <div className="acp-pick-foot">
              <span>{t("acp.picker.hint")}</span>
              <span className="spacer" />
              <button type="button" className="text-btn" onClick={() => navigate("acp")}>
                {t("acp.picker.manage")}
              </button>
            </div>
          </>
        )}
      </Popover>
    </>
  );
}
