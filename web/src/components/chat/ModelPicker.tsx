import { useCallback, useEffect, useRef, useState } from "react";
import { capabilityBadges, transportLabel, type AcpAgent } from "../../api/acp";
import type { Provider } from "../../api/types";
import {
  BotIcon,
  CheckIcon,
  ChevronDown,
  ChevronRightIcon,
  PlusIcon,
  SearchIcon,
  SettingsIcon,
  XIcon,
} from "../../brand/Icons";
import { ProviderIcon } from "../../brand/ProviderIcon";
import { navigate } from "../../hooks/useHashRoute";
import { useT } from "../../i18n";
import { modelList } from "../../lib/modelList";
import { protocolBadgeLabel } from "../../lib/sessionGoal";
import { Popover } from "../ui";

const vendorOf = (p: Provider) => (p.kind === "mock" ? "mock" : p.vendor);

/** Compact single-line capability summary matching the refined ACP picker layout. */
function acpSummary(a: AcpAgent): string {
  const transport = transportLabel(a.transport).replace(/^(stdio|ssh|http|ws)\s*·\s*/, "");
  const badges = capabilityBadges(a.probe);
  const head = [transport, ...badges.slice(0, 2)].filter(Boolean).join(" · ");
  const extra = badges.length > 2 ? ` +${badges.length - 2}` : "";
  return `${head}${extra}`;
}

/** Native model selector pill matching the ACP model picker, with integrated search & custom model input. */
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
        className="model-menu native-model-pop"
      >
        <div className="pop-search">
          <SearchIcon size={14} />
          <input
            ref={inputRef}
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
          {query && (
            <button
              type="button"
              className="pop-search-clear"
              aria-label={t("picker.clearFilter")}
              onClick={() => {
                setQuery("");
                inputRef.current?.focus();
              }}
            >
              <XIcon size={12} />
            </button>
          )}
        </div>
        <div className="pop-section-head">
          <span>{provider.name}</span>
          <span className="pop-count mono">{filtered.length}</span>
        </div>
        <div className="pop-list" role="listbox" aria-label={t("picker.model")}>
          {filtered.map((m) => {
            const selected = m === shownModel;
            return (
              <button
                key={m}
                type="button"
                role="option"
                aria-selected={selected}
                className={`pop-row ${selected ? "on" : ""}`}
                onClick={() => pick(m)}
              >
                <span className="pop-icon-box">
                  <ProviderIcon vendor={vendor} size={14} />
                </span>
                <span className="pop-row-text">
                  <span className="pop-row-title">
                    <span className="mono">{m}</span>
                    {m === provider.default_model && (
                      <span className="pop-tag">{t("picker.defaultTag")}</span>
                    )}
                  </span>
                </span>
                {selected && (
                  <span className="pop-check">
                    <CheckIcon size={14} stroke={2} />
                  </span>
                )}
              </button>
            );
          })}
          {trimmed && !exactMatch && (
            <button
              type="button"
              role="option"
              aria-selected={false}
              className="pop-row pop-row-custom"
              onClick={() => pick(trimmed)}
            >
              <span className="pop-icon-box pop-icon-accent">
                <PlusIcon size={14} />
              </span>
              <span className="pop-row-text">
                <span className="pop-row-title">
                  <span className="mono">{trimmed}</span>
                </span>
                <span className="pop-row-sub">{t("picker.useCustomModel")}</span>
              </span>
              <kbd className="pop-kbd">Enter</kbd>
            </button>
          )}
        </div>
        <div className="pop-foot">
          <span>{models === "failed" ? t("composer.modelListFailed") : t("picker.customModelHint")}</span>
        </div>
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
  const filterRef = useRef<HTMLInputElement>(null);
  const close = useCallback(() => setOpen(false), []);
  const t = useT();
  const [filter, setFilter] = useState("");
  const agents = (acpAgents ?? []).filter((a) => a.enabled);
  const agent = agents.find((a) => a.id === acpAgentId);
  const hybrid = !!onAcpAgent && agents.length > 0;
  const q = filter.trim().toLowerCase();
  const shownProviders = q ? providers.filter((p) => `${p.name} ${p.default_model}`.toLowerCase().includes(q)) : providers;
  const shownAgents = q
    ? agents.filter((a) => `${a.name} ${protocolBadgeLabel(a.options.protocol)} ${transportLabel(a.transport)}`.toLowerCase().includes(q))
    : agents;

  useEffect(() => {
    if (!open) return;
    setFilter("");
    if (hybrid) requestAnimationFrame(() => filterRef.current?.focus());
  }, [open, hybrid]);

  return (
    <>
      {!agent && provider && (
        <NativeModelPicker provider={provider} model={model} onModel={onModel} />
      )}
      <button
        ref={button}
        type="button"
        className={`tool-btn model-btn ${open ? "open" : ""}`}
        title={agent ? t("acp.badge", { name: agent.name }) : provider?.name || t("picker.choose")}
        onClick={() => setOpen(!open)}
        aria-haspopup="dialog"
        aria-expanded={open}
      >
        {agent ? <BotIcon size={14} /> : provider ? <ProviderIcon vendor={vendorOf(provider)} size={14} /> : <span className="picker-dot" />}
        <span className="model-btn-name">{agent ? t("acp.badge", { name: agent.name }) : provider?.name || t("picker.choose")}</span>
        <ChevronDown size={12} />
      </button>
      <Popover anchor={button} open={open} onClose={close} placement="top" align="end" role="dialog" className="agent-picker-pop">
        {hybrid && (
          <div className="pop-search">
            <SearchIcon size={14} />
            <input
              ref={filterRef}
              value={filter}
              placeholder={t("acp.picker.filter")}
              aria-label={t("acp.picker.filter")}
              onChange={(e) => setFilter(e.target.value)}
            />
            <span className="pop-count mono">{`${shownProviders.length} + ${shownAgents.length}`}</span>
          </div>
        )}
        <div className="agent-picker-body">
          <div className="pop-group">
            <div className="pop-section-head">
              <span>{hybrid ? t("acp.picker.native") : t("picker.provider")}</span>
              {hybrid && <span className="pop-section-meta">{t("acp.picker.nativeSub")}</span>}
            </div>
            <div className="pop-list">
              {shownProviders.map((p) => {
                const selected = !agent && p.id === provider?.id;
                return (
                  <button
                    key={p.id}
                    type="button"
                    className={`pop-row ${selected ? "on" : ""}`}
                    onClick={() => {
                      onAcpAgent?.(null);
                      onProvider(p.id);
                      onModel("");
                      setOpen(false);
                    }}
                  >
                    <span className="pop-icon-box">
                      <ProviderIcon vendor={vendorOf(p)} size={14} />
                    </span>
                    <span className="pop-row-text">
                      <span className="pop-row-title">{p.name}</span>
                      <span className="pop-row-sub mono">{p.default_model || p.kind}</span>
                    </span>
                    {selected && (
                      <span className="pop-check">
                        <CheckIcon size={14} stroke={2} />
                      </span>
                    )}
                  </button>
                );
              })}
            </div>
          </div>
          {hybrid && (
            <div className="pop-group bordered">
              <div className="pop-section-head">
                <span>{t("acp.picker.external")}</span>
                <span className="pop-section-meta mono">ACP</span>
              </div>
              <div className="pop-list">
                {shownAgents.map((a) => {
                  const selected = a.id === agent?.id;
                  const tone = !a.probe ? "idle" : a.probe.ok ? "ok" : "error";
                  const proto = a.options.protocol === "codex_app_server" ? "codex" : "acp";
                  return (
                    <button
                      key={a.id}
                      type="button"
                      className={`pop-row ${selected ? "on" : ""}`}
                      onClick={() => {
                        onAcpAgent?.(a.id);
                        setOpen(false);
                      }}
                    >
                      <span className="pop-icon-box">
                        <BotIcon size={15} />
                        <span className={`ssh-dot ${tone}`} />
                      </span>
                      <span className="pop-row-text">
                        <span className="pop-row-title">
                          <span>{t("acp.badge", { name: a.name })}</span>
                          <span className={`acp-proto-pill ${proto}`}>{protocolBadgeLabel(a.options.protocol)}</span>
                        </span>
                        <span className="pop-row-sub mono">{acpSummary(a)}</span>
                      </span>
                      {selected && (
                        <span className="pop-check">
                          <CheckIcon size={14} stroke={2} />
                        </span>
                      )}
                    </button>
                  );
                })}
              </div>
            </div>
          )}
        </div>
        {hybrid && (
          <div className="agent-picker-foot">
            <button
              type="button"
              className="agent-picker-manage"
              onClick={() => {
                setOpen(false);
                navigate("acp");
              }}
            >
              <span className="agent-picker-manage-label">
                <SettingsIcon size={14} />
                <span>{t("acp.picker.manage")}</span>
              </span>
              <ChevronRightIcon size={14} />
            </button>
            <p className="agent-picker-hint">{t("acp.picker.hint")}</p>
          </div>
        )}
      </Popover>
    </>
  );
}
