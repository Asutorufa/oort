import { AnimatePresence, motion } from "motion/react";
import { useEffect, useId, useState } from "react";
import { errorText, providers } from "../api";
import {
  type ProviderDefaults,
  type ProviderKind,
  type ProviderTest,
  type ReasoningEffort,
  type ServerToolConfig,
  type Vendor,
} from "../api/types";
import { modelCatalog, type CatalogVendors } from "../api/modelCatalog";
import {
  catalogPreset,
  detectRegion,
  getSearchEngines,
  getVendorPreset,
  type VendorPreset,
  type RegionId,
} from "../api/vendorCatalog";
import { ChevronDown, ModelIcon, RefreshIcon, Spinner, TrashIcon } from "../brand/Icons";
import { ProviderIcon } from "../brand/ProviderIcon";
import { ConfirmModal, ErrorBar } from "../components/common";
import { useI18n } from "../i18n";
import { KeyValueEditor, SecretInput } from "../components/forms";
import { Checkbox, Collapse, Combobox, SegmentedControl, Switch } from "../components/ui";
import { AddButton, EmptyState, HeaderActions, ListItem, useAutoSelect } from "../components/settings/MasterDetail";
import { navigate } from "../hooks/useHashRoute";
import { forgetListedModels, useListedModels } from "../hooks/useListedModels";
import { useModelInfo, useReasoning } from "../hooks/useModelInfo";
import { useResource } from "../hooks/useResource";
import { enter, spring, tap } from "../lib/motion";
import { editText, parseExtraBody, setPath, type JsonObject } from "./providers/extraBody";
import { blank, contextPresets, DEFAULT_CONTEXT, KNOWN_DEFAULT_URLS, OUTPUT_PRESETS, toForm, toInput, type Form } from "./providers/form";
import { OpenRouterOptions } from "./providers/OpenRouterOptions";
import { Label, NumberField, ResultBanner, Section, SliderField } from "./providers/parts";
import { VendorOptions } from "./providers/VendorOptions";
import { VendorPicker } from "./providers/VendorPicker";

// ----- view ----------------------------------------------------------------------------------

export function ProvidersView({ selected }: { selected: string | null }) {
  const list = useResource(providers.list);
  const current = list.data?.find((p) => p.id === selected) ?? null;
  const isNew = selected === "new";
  const [form, setForm] = useState<Form>(blank);
  const [error, setError] = useState<string | null>(null);
  const [formTest, setFormTest] = useState<ProviderTest | "running" | null>(null);
  const [ping, setPing] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const [models, setModels] = useState<string[]>([]);
  const [modelsState, setModelsState] = useState<"idle" | "loading" | { error: string }>("idle");
  const [advanced, setAdvanced] = useState(false);
  const [saving, setSaving] = useState(false);
  const [catalog, setCatalog] = useState<CatalogVendors | null>(null);
  const ids = { name: useId(), base: useId(), model: useId(), temp: useId(), timeout: useId() };

  // While rendering and not in an effect, so the last provider's values are never drawn on this one's page.
  const page = current ? current.id : isNew ? "new" : null;
  const version = `${page} ${current?.updated_at}`;
  const [shown, setShown] = useState<string | null>(null);
  if (shown !== version) {
    setShown(version);
    setForm(current ? toForm(current) : blank);
    setFormTest(null);
    setError(null);
    setModels([]);
    setModelsState("idle");
  }

  useEffect(() => {
    let live = true;
    // Without it only the built-in vendors are offered.
    modelCatalog.vendors().then((c) => live && setCatalog(c), () => {});
    return () => {
      live = false;
    };
  }, []);

  // The models known without a key; the provider's own list replaces them.
  const known = useListedModels(form.kind === "mock" ? null : page, form.vendor, form.base_url.trim());
  const listed = known ?? [];

  const info = useModelInfo(current?.id ?? null, current || isNew ? form.default_model.trim() : "", toInput(form));
  const reasoning = useReasoning(info, form.defaults.reasoning_effort);

  useAutoSelect("models", list.data, selected, (p) => p.is_enabled);

  const set = <K extends keyof Form>(k: K, v: Form[K]) => setForm((f) => ({ ...f, [k]: v }));
  const dirty = !!current && JSON.stringify(form) !== JSON.stringify(toForm(current));
  const setD = <K extends keyof ProviderDefaults>(k: K, v: ProviderDefaults[K]) => setForm((f) => ({ ...f, defaults: { ...f.defaults, [k]: v } }));
  const { t, fmt } = useI18n();
  const renewed = (c: CatalogVendors) => {
    forgetListedModels();
    setCatalog(c);
  };
  const presetOf = (vendor: Vendor): VendorPreset => {
    const listed = catalog?.vendors.find((v) => v.id === vendor);
    return listed ? catalogPreset(listed) : getVendorPreset(vendor);
  };
  const preset = presetOf(form.vendor);
  const catalogEntry = catalog?.vendors.find((v) => v.id === form.vendor);
  const vendorName = preset.id === form.vendor ? preset.name : form.vendor;
  const proto = preset.protocols.find((p) => p.kind === form.kind) ?? preset.protocols[0];
  const activeRegion = detectRegion(proto, form.base_url);
  const searchEngines = getSearchEngines(proto, activeRegion);
  const isMock = form.kind === "mock";
  const extraBodyStatus = parseExtraBody(form.extra_body_text);
  /** Controls change their own part of `extra_body`; the Advanced text follows. */
  const editExtra = (change: (body: JsonObject | null) => JsonObject | null) =>
    setForm((f) => ({ ...f, extra_body_text: editText(f.extra_body_text, change) }));

  /** Whether the URL is a vendor's own, and not one the user typed. */
  const isAutoUrl = (f: Form) => {
    const url = f.base_url.trim();
    return !url || KNOWN_DEFAULT_URLS.has(url) || presetOf(f.vendor).protocols.some((p) => p.defaultBaseUrl === url);
  };

  const selectVendor = (v: Vendor) => {
    if (current) return;
    const nextPreset = presetOf(v);
    const nextProto = nextPreset.protocols[0];
    setForm((f) => {
      const autoUrl = isAutoUrl(f);
      return {
        ...f,
        vendor: v,
        kind: nextProto.kind,
        base_url: autoUrl ? (nextPreset.id === "openai" || nextPreset.id === "anthropic" || nextPreset.id === "gemini" ? "" : nextProto.defaultBaseUrl) : f.base_url,
        default_server_tools: {},
      };
    });
  };

  const selectProtocol = (kind: ProviderKind) => {
    if (current) return;
    const nextProto = preset.protocols.find((p) => p.kind === kind);
    if (!nextProto) return;
    setForm((f) => {
      const autoUrl = isAutoUrl(f);
      const matchedRegion = activeRegion ? nextProto.regions?.find((r) => r.id === activeRegion.id) : null;
      const nextUrl =
        nextProto.kind === "openai" && f.vendor === "openai"
          ? ""
          : (matchedRegion?.baseUrl ?? nextProto.defaultBaseUrl);
      return {
        ...f,
        kind,
        base_url: autoUrl ? nextUrl : f.base_url,
      };
    });
  };

  const selectRegion = (regionId: RegionId) => {
    const target = proto.regions?.find((r) => r.id === regionId);
    if (!target) return;
    setForm((f) => {
      const curWs = f.default_server_tools.web_search;
      let nextServerTools = f.default_server_tools;
      if (curWs?.search_engine && target.searchEngines?.length) {
        const validInTarget = target.searchEngines.some((e) => e.value === curWs.search_engine);
        if (!validInTarget) {
          nextServerTools = {
            ...f.default_server_tools,
            web_search: { ...curWs, search_engine: null },
          };
        }
      }
      return {
        ...f,
        base_url: target.baseUrl,
        default_server_tools: nextServerTools,
      };
    });
  };

  const setServerTool = (updater: (cur: ServerToolConfig) => ServerToolConfig) => {
    setForm((f) => ({ ...f, default_server_tools: updater(f.default_server_tools ?? {}) }));
  };

  const testForm = async () => {
    setFormTest("running");
    try {
      const r = await providers.test(current?.id ?? null, { ...toInput(form), ping });
      setFormTest(r);
      if (r.models.length) setModels(r.models.map((m) => m.replace(/^models\//, "")));
    } catch (e) {
      setFormTest({ ok: false, latency_ms: 0, model_checked: null, model_found: null, models: [], error: errorText(e) });
    }
  };

  const fetchModels = async () => {
    setModelsState("loading");
    try {
      const r = await providers.models(current?.id ?? null, toInput(form));
      setModels(r.models);
      setModelsState("idle");
    } catch (e) {
      setModelsState({ error: errorText(e).replace(/^list models:\s*/, "") });
    }
  };

  const save = async () => {
    if (extraBodyStatus.error) {
      setError(t("prov.extraBodyInvalid"));
      return;
    }
    setSaving(true);
    try {
      const saved = current ? await providers.update(current.id, toInput(form)) : await providers.create(toInput(form));
      await list.reload();
      navigate("models", saved.id);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving(false);
    }
  };

  const remove = async () => {
    setConfirm(false);
    if (!current) return;
    try {
      await providers.remove(current.id);
      await list.reload();
      navigate("models");
    } catch (e) {
      setError(errorText(e));
    }
  };

  const modelIds = models.length ? models : listed.map((m) => m.id);
  const contextWindow = info?.context_window ?? null;
  const defaultWindow = Math.min(contextWindow ?? DEFAULT_CONTEXT, DEFAULT_CONTEXT);
  const basePlaceholder = isMock
    ? t("prov.baseUnused")
    : preset.baseRequired
      ? t("prov.baseRequired")
      : t("prov.baseDefault", { url: proto.defaultBaseUrl });
  const supportedTools = proto.serverTools;
  const hasAnyServerTools = Object.keys(supportedTools).length > 0;

  if (list.data?.length === 0 && !isNew)
    return (
      <>
        <HeaderActions>
          <AddButton label={t("common.add")} onClick={() => navigate("models", "new")} />
        </HeaderActions>
        <ErrorBar error={list.error} />
        <EmptyState icon={<ModelIcon size={20} />} title={t("prov.emptyTitle")} action={{ label: t("common.add"), onClick: () => navigate("models", "new") }}>
          {t("prov.emptyHint")}
        </EmptyState>
      </>
    );

  return (
    <div className={`master-detail ${(current || isNew) ? "has-selection" : ""}`}>
      <HeaderActions>
        <AddButton label={t("common.add")} onClick={() => navigate("models", "new")} />
      </HeaderActions>
      <aside className="pane left">
        <ErrorBar error={list.error} />
        <ul className="md-list">
          {(list.data ?? []).map((p) => (
            <ListItem
              key={p.id}
              selected={p.id === selected}
              onSelect={() => navigate("models", p.id)}
              icon={<ProviderIcon vendor={p.kind === "mock" ? "mock" : p.vendor} />}
              title={p.name}
              sub={p.default_model || t("prov.noDefaultModel")}
              mono
              off={p.is_enabled ? undefined : t("common.disabled")}
            />
          ))}
        </ul>
      </aside>

      <main className="pane detail pf-pane">
        {current || isNew ? (
          <motion.div className="pf" key={current?.id ?? "new"} variants={enter} initial="hidden" animate="shown">
            <header className="pf-head">
              <div>
                <h2>{current ? current.name : t("prov.add")}</h2>
                {(isMock || !current) && <p>{current ? `Mock · ${t("prov.sub.mock")}` : t("prov.addSub")}</p>}
              </div>
              <div className="pf-head-aside">
                <span className="pf-status">{form.is_enabled ? t("common.enabled") : t("common.disabled")}</span>
                <Switch checked={form.is_enabled} onChange={(v) => set("is_enabled", v)} />
              </div>
            </header>
            <ErrorBar error={error} onDismiss={() => setError(null)} />

            {current && !isMock && (
              <div className="pf-type">
                <span className="vendor-row-logo">
                  <ProviderIcon vendor={form.vendor} size={18} />
                </span>
                <span className="vendor-row-text">
                  <span className="vendor-row-name">{vendorName}</span>
                  <span className="vendor-row-host">{proto.label}</span>
                </span>
                <span className="pf-type-note">{t("prov.typeLocked")}</span>
              </div>
            )}
            {!current && (
              <div className="pf-vendor">
                <VendorPicker value={form.vendor} name={vendorName} catalog={catalog} onCatalog={renewed} onPick={selectVendor} />
                <Collapse open={preset.protocols.length > 1}>
                  <div className="pf-protocol-bar">
                    <Label>{t("prov.protocol")}</Label>
                    <SegmentedControl<ProviderKind>
                      full
                      ariaLabel={t("prov.protocol")}
                      value={form.kind}
                      onChange={selectProtocol}
                      options={preset.protocols.map((p) => ({
                        value: p.kind,
                        label: p.recommended ? `${p.label} (${t("prov.protocolRecommended")})` : p.label,
                      }))}
                    />
                  </div>
                </Collapse>
              </div>
            )}

            <Section title={t("prov.connection")} description={t("prov.connectionSub")}>
              {!isMock && proto.regions && proto.regions.length > 1 && (
                <div className="pf-field">
                  <Label>{t("prov.region")}</Label>
                  <SegmentedControl<RegionId | "">
                    full
                    ariaLabel={t("prov.region")}
                    value={activeRegion?.id ?? ""}
                    onChange={(r) => r && selectRegion(r)}
                    options={proto.regions.map((r) => ({
                      value: r.id,
                      label: `${r.id === "cn" ? t("prov.regionCn") : t("prov.regionGlobal")} (${r.host})`,
                    }))}
                  />
                </div>
              )}
              <div className="pf-grid">
                <div className="pf-field">
                  <Label htmlFor={ids.name}>{t("prov.name")}</Label>
                  <input id={ids.name} value={form.name} placeholder={t("prov.example", { value: vendorName })} onChange={(e) => set("name", e.target.value)} />
                </div>
                <div className="pf-field">
                  <Label htmlFor={ids.base}>{t("prov.baseUrl")}</Label>
                  <input id={ids.base} value={form.base_url} placeholder={basePlaceholder} disabled={isMock} onChange={(e) => set("base_url", e.target.value)} />
                  <span className="field-hint">{preset.baseRequired ? t("prov.baseRequiredHint") : t("prov.baseOptionalHint")}</span>
                </div>
              </div>
              {!isMock && (
                <div className="pf-field">
                  <Label hint={catalogEntry?.doc ? <a className="field-hint" href={catalogEntry.doc} target="_blank" rel="noreferrer">{t("cat.docs")}</a> : preset.apiKeyOptional ? <span className="field-hint">{t("prov.apiKeyOptional")}</span> : undefined}>
                    {t("prov.apiKey")}
                  </Label>
                  <SecretInput current={current?.api_key} source={current?.api_key_source} value={form.api_key} onChange={(v) => set("api_key", v)} envName={preset.env} />
                </div>
              )}
            </Section>

            {!isMock && (
              <Section title={t("prov.serverTools")} description={t("prov.serverToolsSub")}>
                {hasAnyServerTools ? (
                  <div className="pf-server-tools">
                    {supportedTools.web_search && (
                      <div className={`pf-tool-row ${searchEngines.length > 0 ? "pf-tool-row-col" : ""}`}>
                        <div className={searchEngines.length > 0 ? "pf-tool-row-top" : "pf-tool-info"} style={searchEngines.length > 0 ? undefined : { display: "contents" }}>
                          <div className="pf-tool-info">
                            <div className="pf-tool-title">
                              <span>{t("prov.toolWebSearch")}</span>
                              <span className="pill tiny mono">{supportedTools.web_search}</span>
                            </div>
                            <span className="field-hint">{t("prov.toolWebSearchDesc")}</span>
                            {form.vendor === "zai" && form.kind === "openai_compatible" && (
                              <span className="field-hint">{t("prov.zaiChatWebSearchConflict")}</span>
                            )}
                          </div>
                          <Switch
                            checked={!!form.default_server_tools.web_search?.enabled}
                            onChange={(on) =>
                              setServerTool((cur) => ({
                                ...cur,
                                web_search: on
                                  ? { ...cur.web_search, enabled: true, max_uses: cur.web_search?.max_uses ?? 5 }
                                  : null,
                              }))
                            }
                          />
                        </div>
                        {searchEngines.length > 0 && (
                          <Collapse open={!!form.default_server_tools.web_search?.enabled}>
                            <div className="pf-field">
                              <span className="field-hint">{t("prov.searchEngine")}</span>
                              <div className="preset-chips">
                                {searchEngines.map((e) => {
                                  const selectedEngine = form.default_server_tools.web_search?.search_engine || searchEngines[0]?.value;
                                  const on = selectedEngine === e.value;
                                  return (
                                    <button
                                      key={e.value}
                                      type="button"
                                      className={`mini-chip mono ${on ? "on" : ""}`}
                                      onClick={() =>
                                        setServerTool((cur) => ({
                                          ...cur,
                                          web_search: {
                                            ...cur.web_search,
                                            enabled: true,
                                            max_uses: cur.web_search?.max_uses ?? 5,
                                            search_engine: e.value,
                                          },
                                        }))
                                      }
                                    >
                                      {e.label}
                                    </button>
                                  );
                                })}
                              </div>
                            </div>
                          </Collapse>
                        )}
                      </div>
                    )}
                    {supportedTools.url_context && (
                      <div className="pf-tool-row">
                        <div className="pf-tool-info">
                          <div className="pf-tool-title">
                            <span>{t("prov.toolUrlContext")}</span>
                            <span className="pill tiny mono">{supportedTools.url_context}</span>
                          </div>
                          <span className="field-hint">{t("prov.toolUrlContextDesc")}</span>
                        </div>
                        <Switch
                          checked={!!form.default_server_tools.url_context}
                          onChange={(on) => setServerTool((cur) => ({ ...cur, url_context: on }))}
                        />
                      </div>
                    )}
                    {supportedTools.code_execution && (
                      <div className="pf-tool-row">
                        <div className="pf-tool-info">
                          <div className="pf-tool-title">
                            <span>{t("prov.toolCodeExecution")}</span>
                            <span className="pill tiny mono">{supportedTools.code_execution}</span>
                          </div>
                          <span className="field-hint">{t("prov.toolCodeExecutionDesc")}</span>
                        </div>
                        <Switch
                          checked={!!form.default_server_tools.code_execution}
                          onChange={(on) => setServerTool((cur) => ({ ...cur, code_execution: on }))}
                        />
                      </div>
                    )}
                    {supportedTools.file_search && (
                      <div className="pf-tool-row pf-tool-row-col">
                        <div className="pf-tool-row-top">
                          <div className="pf-tool-info">
                            <div className="pf-tool-title">
                              <span>{t("prov.toolFileSearch")}</span>
                              <span className="pill tiny mono">{supportedTools.file_search}</span>
                            </div>
                            <span className="field-hint">{t("prov.toolFileSearchDesc")}</span>
                          </div>
                          <Switch
                            checked={!!form.default_server_tools.file_search?.enabled}
                            onChange={(on) =>
                              setServerTool((cur) => ({
                                ...cur,
                                file_search: on
                                  ? { enabled: true, vector_store_ids: cur.file_search?.vector_store_ids ?? [] }
                                  : null,
                              }))
                            }
                          />
                        </div>
                        <Collapse open={!!form.default_server_tools.file_search?.enabled}>
                          <input
                            className="mono"
                            placeholder={t("prov.vectorStorePlaceholder")}
                            value={(form.default_server_tools.file_search?.vector_store_ids ?? []).join(", ")}
                            onChange={(e) =>
                              setServerTool((cur) => ({
                                ...cur,
                                file_search: {
                                  enabled: true,
                                  vector_store_ids: e.target.value
                                    .split(",")
                                    .map((s) => s.trim())
                                    .filter(Boolean),
                                },
                              }))
                            }
                          />
                        </Collapse>
                      </div>
                    )}
                  </div>
                ) : (
                  <p className="field-hint">{t("prov.serverToolsUnsupported")}</p>
                )}
              </Section>
            )}

            <Section title={t("prov.model")} description={t("prov.modelSub")}>
              <div className="pf-field">
                <Label
                  htmlFor={ids.model}
                  hint={
                    <button type="button" className="btn ghost small" onClick={fetchModels} disabled={modelsState === "loading"}>
                      {modelsState === "loading" ? <Spinner size={13} /> : <RefreshIcon size={13} />}
                      {t("prov.fetchModels")}
                    </button>
                  }
                >
                  {t("prov.defaultModel")}
                </Label>
                <Combobox value={form.default_model} onChange={(v) => set("default_model", v)} options={modelIds} placeholder={preset.defaultModel ? t("prov.example", { value: preset.defaultModel }) : "model-id"} />
                <AnimatePresence mode="wait" initial={false}>
                  <motion.span
                    key={typeof modelsState === "object" ? "err" : models.length ? "n" : listed.length ? "known" : known || isMock ? "none" : "wait"}
                    className={`field-hint ${typeof modelsState === "object" ? "error-text" : ""}`}
                    initial={{ opacity: 0 }}
                    animate={{ opacity: 1 }}
                    exit={{ opacity: 0 }}
                    transition={{ duration: 0.12 }}
                  >
                    {typeof modelsState === "object"
                      ? t("prov.modelsError", { error: modelsState.error })
                      : models.length
                        ? t("prov.modelsFound", { count: models.length })
                        : listed.length
                          ? t("cat.modelsKnown", { count: listed.length })
                          : known || isMock
                            ? t("prov.modelsHint")
                            : "\u00a0"}
                  </motion.span>
                </AnimatePresence>
              </div>
            </Section>

            <Section title={t("prov.generation")} description={t("prov.generationSub")}>
              <div className="pf-field">
                <Label>{t("reasoning.label")}</Label>
                <SegmentedControl<ReasoningEffort>
                  full
                  ariaLabel={t("reasoning.label")}
                  value={reasoning.value}
                  onChange={(v) => setD("reasoning_effort", v)}
                  options={reasoning.options}
                />
                <AnimatePresence mode="wait" initial={false}>
                  <motion.span key={reasoning.note ?? reasoning.value} className="field-hint" initial={{ opacity: 0, y: -2 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0 }} transition={{ duration: 0.12 }}>
                    {reasoning.note ?? (reasoning.fixed ? t("reasoning.fixed") : reasoning.description)}
                  </motion.span>
                </AnimatePresence>
              </div>

              <SliderField
                id={ids.temp}
                label="Temperature"
                value={form.defaults.temperature}
                onChange={(v) => setD("temperature", v)}
                max={2}
                step={0.05}
                rest={1}
                hint={t("prov.temperatureHint")}
              />
              {!isMock && (
                <VendorOptions
                  vendor={form.vendor}
                  kind={form.kind}
                  defaults={form.defaults}
                  setDefault={setD}
                  extraBody={extraBodyStatus.value}
                  extraBodyBroken={extraBodyStatus.error}
                  setExtra={(path, value) => editExtra((b) => setPath(b, path, value))}
                />
              )}

              <div className="pf-grid">
                <div className="pf-field">
                  <Label>{t("prov.maxOutput")}</Label>
                  <NumberField value={form.defaults.max_output_tokens} onChange={(v) => setD("max_output_tokens", v)} placeholder={t("prov.default")} presets={OUTPUT_PRESETS} />
                </div>
                <div className="pf-field">
                  <Label>{t("prov.contextWindow")}</Label>
                  <NumberField value={form.defaults.context_window} onChange={(v) => setD("context_window", v)} placeholder={t("prov.defaultValue", { n: fmt.number(defaultWindow) })} presets={contextPresets(contextWindow)} />
                  <span className="field-hint">
                    {contextWindow ? `${t("cat.contextMax", { n: fmt.number(contextWindow) })} ` : ""}
                    {t("prov.contextHint")}
                  </span>
                </div>
              </div>
            </Section>

            {form.vendor === "openrouter" && !isMock && (
              <OpenRouterOptions
                providerId={current?.id ?? null}
                kind={form.kind}
                baseUrl={form.base_url}
                model={form.default_model}
                models={models}
                extraBody={extraBodyStatus.value}
                extraBodyBroken={extraBodyStatus.error}
                editExtra={editExtra}
              />
            )}

            <section className="pf-section">
              <button type="button" className="pf-disclosure" aria-expanded={advanced} onClick={() => setAdvanced(!advanced)}>
                <div>
                  <h3>{t("prov.advanced")}</h3>
                  <p>{t("prov.advancedSub")}</p>
                </div>
                <motion.span animate={{ rotate: advanced ? 180 : 0 }} transition={spring} className="pf-disclosure-chev">
                  <ChevronDown size={16} />
                </motion.span>
              </button>
              <Collapse open={advanced}>
                <div className="pf-section-body pf-advanced">
                  <div className="pf-grid">
                    <div className="pf-field">
                      <Label htmlFor={ids.timeout}>{t("prov.timeout")}</Label>
                      <div className="input-affix">
                        <input
                          id={ids.timeout}
                          inputMode="numeric"
                          className="tabular"
                          value={form.defaults.timeout_secs}
                          onChange={(e) => setD("timeout_secs", Number(e.target.value.replace(/[^\d]/g, "")) || 0)}
                        />
                        <span className="affix-text">{t("prov.seconds")}</span>
                      </div>
                      <span className="field-hint">{t("prov.timeoutHint")}</span>
                    </div>
                    <div className="pf-field">
                      <Label>{t("prov.autoRetry")}</Label>
                      <div className="pf-inline">
                        <Switch checked={form.auto_retry.enabled} onChange={(v) => set("auto_retry", { ...form.auto_retry, enabled: v })} />
                        <span className="muted">{t("prov.upTo")}</span>
                        <div className="input-affix narrow">
                          <input
                            inputMode="numeric"
                            className="tabular"
                            disabled={!form.auto_retry.enabled}
                            value={form.auto_retry.max_attempts}
                            onChange={(e) => set("auto_retry", { ...form.auto_retry, max_attempts: Math.min(10, Math.max(1, Number(e.target.value.replace(/[^\d]/g, "")) || 1)) })}
                          />
                          <span className="affix-text">{t("prov.times")}</span>
                        </div>
                      </div>
                      <span className="field-hint">{t("prov.autoRetryHint")}</span>
                    </div>
                  </div>
                  <KeyValueEditor
                    title={t("prov.headers")}
                    hint={t("prov.headersHint")}
                    addLabel={t("prov.addHeader")}
                    emptyText={t("prov.noHeaders")}
                    keyPlaceholder={t("prov.headerName")}
                    value={form.extra_headers}
                    onChange={(v) => set("extra_headers", v)}
                  />
                  <div className="pf-field">
                    <Label>{t("prov.extraBody")}</Label>
                    <textarea
                      rows={4}
                      className="mono"
                      placeholder='{"enable_thinking": true}'
                      value={form.extra_body_text}
                      onChange={(e) => set("extra_body_text", e.target.value)}
                    />
                    <span className={`field-hint ${extraBodyStatus.error ? "error-text" : ""}`}>
                      {extraBodyStatus.error ? t("prov.extraBodyInvalid") : t("prov.extraBodyHint")}
                    </span>
                  </div>
                </div>
              </Collapse>
            </section>

            {current && (
              <div className="pf-danger">
                <div>
                  <b>{t("prov.deleteSection")}</b>
                  <p>{t("prov.deleteSectionBody")}</p>
                </div>
                <button className="btn danger-outline" onClick={() => setConfirm(true)}>
                  <TrashIcon size={14} /> {t("common.delete")}
                </button>
              </div>
            )}

            <div className="pf-footer">
              <ResultBanner result={formTest} />
              {/* Two blocks that wrap as units: testing on the left, committing the form on the right. */}
              <div className="pf-actions">
                <div className="pf-actions-test">
                  <motion.button whileTap={tap} className="pf-btn secondary" onClick={testForm} disabled={formTest === "running"} title={t("prov.testHint")}>
                    {formTest === "running" ? <Spinner size={13} /> : null}
                    {t("prov.testConnection")}
                  </motion.button>
                  <span title={t("prov.pingHint")}>
                    <Checkbox checked={ping} onChange={setPing} label={t("prov.ping")} />
                  </span>
                </div>
                <div className="pf-actions-commit">
                  <button className="pf-btn quiet" disabled={!!current && !dirty} onClick={() => (current ? setForm(toForm(current)) : navigate("models"))}>
                    {current ? t("prov.revert") : t("common.cancel")}
                  </button>
                  <motion.button whileTap={tap} className="pf-btn save" onClick={save} disabled={saving}>
                    {saving && <Spinner size={13} />}
                    {current ? t("common.save") : t("common.create")}
                  </motion.button>
                </div>
              </div>
            </div>
          </motion.div>
        ) : (
          null
        )}
      </main>
      <AnimatePresence>
        {confirm && current && (
          <ConfirmModal
            key="confirm"
            title={t("prov.deleteTitle")}
            body={<p>{t("prov.deleteBody", { name: current.name })}</p>}
            cancelLabel={t("common.keep")}
            confirmLabel={t("common.deleteConfirm")}
            onConfirm={remove}
            onClose={() => setConfirm(false)}
          />
        )}
      </AnimatePresence>
    </div>
  );
}
