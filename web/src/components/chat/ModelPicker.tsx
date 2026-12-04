import { useCallback, useEffect, useRef, useState } from "react";
import { capabilityBadges, transportLabel, type AcpAgent } from "../../api/acp";
import type { Provider } from "../../api/types";
import { ProviderIcon } from "../../brand/ProviderIcon";
import { useT } from "../../i18n";
import { BotIcon, ChevronDown } from "../../brand/Icons";
import { navigate } from "../../hooks/useHashRoute";
import { modelList } from "../../lib/modelList";
import { Combobox, Popover } from "../ui";

/** A composer button showing the model (or provider); opens a popover to change either. */
const vendorOf = (p: Provider) => (p.kind === "mock" ? "mock" : p.vendor);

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
  const shownModel = model.trim() || provider?.default_model || "";
  const t = useT();
  const [models, setModels] = useState<string[] | "failed">([]);
  const providerId = provider?.id;
  const [filter, setFilter] = useState("");
  const agents = (acpAgents ?? []).filter((a) => a.enabled);
  const agent = agents.find((a) => a.id === acpAgentId);
  const hybrid = !!onAcpAgent && agents.length > 0;
  const q = filter.trim().toLowerCase();
  const shownProviders = q ? providers.filter((p) => `${p.name} ${p.default_model}`.toLowerCase().includes(q)) : providers;
  const shownAgents = q ? agents.filter((a) => `${a.name} ${transportLabel(a.transport)}`.toLowerCase().includes(q)) : agents;

  // Suggestions for the model field, fetched once the picker is opened.
  useEffect(() => {
    if (!open || !providerId || agent) return;
    let live = true;
    setModels([]);
    modelList(providerId).then(
      (m) => live && setModels(m),
      () => live && setModels("failed"),
    );
    return () => {
      live = false;
    };
  }, [open, providerId, agent]);

  return (
    <>
      <button
        ref={button}
        type="button"
        className="tool-btn model-btn"
        title={agent ? t("acp.badge", { name: agent.name }) : [provider?.name, shownModel].filter(Boolean).join(" · ") || t("picker.choose")}
        onClick={() => setOpen(!open)}
        aria-haspopup="dialog"
        aria-expanded={open}
      >
        {agent ? <BotIcon size={14} /> : provider ? <ProviderIcon vendor={vendorOf(provider)} size={14} /> : <span className="picker-dot" />}
        <span className="model-btn-name">{agent ? t("acp.badge", { name: agent.name }) : shownModel || provider?.name || t("picker.choose")}</span>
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
          {!agent && (
          <>
          <div className="picker-label">{t("picker.model")}</div>
          {/* Enter closes the picker unless the list just used it to pick. */}
          <div onKeyDown={(e) => e.key === "Enter" && !e.defaultPrevented && !e.nativeEvent.isComposing && setOpen(false)}>
            <Combobox
              value={model}
              placeholder={provider?.default_model ? t("picker.defaultModel", { model: provider.default_model }) : t("picker.modelName")}
              onChange={onModel}
              options={models === "failed" ? [] : models}
            />
          </div>
          {models === "failed" && <div className="picker-label">{t("composer.modelListFailed")}</div>}
          </>
          )}
      </Popover>
    </>
  );
}
