import { AnimatePresence } from "motion/react";
import { useEffect, useState } from "react";
import { errorText, mcpServers, presets, providers, sessions, skills } from "../api";
import { APPROVAL_POLICIES, VISUALS, type ApprovalPolicy, type BotField, type Preset, type PresetInput, type ReasoningEffort, type SessionMode, type Visuals } from "../api/types";
import { LayersIcon } from "../brand/Icons";
import { ProviderIcon } from "../brand/ProviderIcon";
import { Checkbox, SegmentedControl, Select, Switch } from "../components/ui";
import { Badge, ConfirmModal, ErrorBar } from "../components/common";
import { Field, FormSection, GroupToggles } from "../components/forms";
import { AddMenu } from "../components/settings/AddMenu";
import { EmptyState, HeaderActions, MasterList, SplitView, useAutoSelect } from "../components/settings/MasterDetail";
import { onImported, openShare } from "../components/share/events";
import { ShareBundleButton } from "../components/share/ShareButtons";
import { navigate } from "../hooks/useHashRoute";
import { useModelInfo, useReasoning } from "../hooks/useModelInfo";
import { useResource } from "../hooks/useResource";
import { useResetOn } from "../hooks/useResetOn";
import { useT } from "../i18n";
import { useStickerCatalog } from "../components/stickers/store";

// The Bot fields (#256) belong to the Bot editor; saving here keeps them.
// Its several folders too: this editor sets the primary one (`workspace_root`) and the server
// keeps the others while that is unchanged.
type Form = Required<Omit<PresetInput, BotField | "workspace_roots">>;

const blank: Form = {
  name: "",
  description: "",
  provider_id: "",
  model: "",
  system_prompt: "You are a helpful assistant.",
  mcp_server_ids: [],
  builtin_tools: false,
  approval_policy: "auto_readonly",
  session_mode: "act",
  skill_ids: [],
  builtin_groups: ["core_ux", "memory", "utilities"],
  workspace_root: null,
  reasoning_effort: "default",
  visuals: "auto",
  sticker_packs: null,
};

const toForm = (p: Preset): Form => ({
  name: p.name,
  description: p.description,
  provider_id: p.provider_id,
  model: p.model,
  system_prompt: p.system_prompt,
  mcp_server_ids: p.mcp_server_ids,
  builtin_tools: p.builtin_tools,
  approval_policy: p.approval_policy,
  session_mode: p.session_mode ?? "act",
  skill_ids: p.skill_ids ?? [],
  builtin_groups: p.builtin_groups ?? [],
  workspace_root: p.workspace_root,
  reasoning_effort: p.reasoning_effort ?? "default",
  visuals: p.visuals ?? "auto",
  sticker_packs: p.sticker_packs ?? null,
});

export function PresetsView({ selected }: { selected: string | null }) {
  const stickerPacks = useStickerCatalog()?.packs.filter((p) => p.enabled) ?? [];
  const t = useT();
  const list = useResource(presets.list);
  const providerList = useResource(providers.list);
  const serverList = useResource(mcpServers.list);
  const skillList = useResource(skills.list);
  const current = list.data?.find((p) => p.id === selected) ?? null;
  const isNew = selected === "new";
  const [form, setForm] = useState<Form>(blank);
  const [error, setError] = useState<string | null>(null);
  const [starting, setStarting] = useState<string | null>(null);
  const [confirm, setConfirm] = useState(false);

  // What a new preset starts with; not a reason to reset one that is being edited.
  const firstProvider = current ? "" : (providerList.data?.[0]?.id ?? "");
  useResetOn([current?.id, current?.updated_at, isNew, firstProvider], () => {
    setForm(current ? toForm(current) : { ...blank, provider_id: firstProvider });
    setError(null);
  });

  useAutoSelect("presets", list.data, selected);
  const { reload } = list;
  useEffect(() => onImported(reload), [reload]);

  const set = <K extends keyof Form>(k: K, v: Form[K]) => setForm((f) => ({ ...f, [k]: v }));
  const providerName = (id: string) => providerList.data?.find((p) => p.id === id)?.name ?? id;
  const provider = providerList.data?.find((p) => p.id === form.provider_id);
  const reasoning = useReasoning(useModelInfo(form.provider_id, form.model.trim() || provider?.default_model || ""), form.reasoning_effort);

  const save = async () => {
    try {
      const saved = current ? await presets.update(current.id, form) : await presets.create(form);
      await list.reload();
      navigate("presets", saved.id);
    } catch (e) {
      setError(errorText(e));
    }
  };

  const start = async (p: Preset) => {
    setStarting(p.id);
    setError(null);
    try {
      const d = await sessions.create({ preset_id: p.id });
      navigate("chat", d.id);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setStarting(null);
    }
  };

  const remove = async () => {
    setConfirm(false);
    if (!current) return;
    try {
      await presets.remove(current.id);
      await list.reload();
      navigate("presets");
    } catch (e) {
      setError(errorText(e));
    }
  };

  const addGroups = [
    [
      { id: "new", label: t("presets.new"), onPick: () => navigate("presets", "new") },
      { id: "import", label: t("share.import.title"), onPick: () => openShare({ type: "import" }) },
    ],
  ];

  if (list.data?.length === 0 && !isNew)
    return (
      <>
        <HeaderActions>
          <AddMenu label={t("common.add")} groups={addGroups} />
        </HeaderActions>
        <ErrorBar error={list.error} />
        <EmptyState icon={<LayersIcon size={20} />} title={t("presets.emptyTitle")} menu={<AddMenu plain label={t("common.add")} groups={addGroups} />}>
          {t("presets.emptyHint")}
        </EmptyState>
      </>
    );

  return (
    <>
      <HeaderActions>
        <AddMenu label={t("common.add")} groups={addGroups} />
      </HeaderActions>
      <SplitView
        list={
          <>
            <ErrorBar error={list.error} />
            <MasterList
              label={t("nav.presets")}
              selected={selected}
              onSelect={(id) => navigate("presets", id)}
              items={(list.data ?? []).map((p) => ({
                id: p.id,
                icon: <LayersIcon size={15} />,
                title: p.name,
                tag: p.model || providerName(p.provider_id),
                sub: `${providerName(p.provider_id)} / ${p.model || t("presets.defaultModel")}`,
                mono: true,
              }))}
            />
          </>
        }
      >
        <ErrorBar error={error} onDismiss={() => setError(null)} />
        {current || isNew ? (
          <div className="form">
            <div className="row">
              <h2>{current ? current.name : t("presets.new")}</h2>
              <span className="spacer" />
              {current && <ShareBundleButton kind={current.is_bot ? "bot" : "preset"} id={current.id} name={current.name} />}
              {current && (
                <button className="btn small" disabled={starting === current.id} title={t("presets.startHint")} onClick={() => start(current)}>
                  {t("presets.start")}
                </button>
              )}
            </div>
            <FormSection title={t("form.basics")}>
              <div className="grid2">
                <Field label={t("presets.name")}>
                  <input value={form.name} onChange={(e) => set("name", e.target.value)} />
                </Field>
                <Field label={t("presets.description")}>
                  <input value={form.description} onChange={(e) => set("description", e.target.value)} />
                </Field>
              </div>
              <div className="grid2">
                <Field label={t("presets.provider")}>
                  <Select
                    ariaLabel={t("presets.provider")}
                    placeholder={t("presets.pickProvider")}
                    value={form.provider_id || null}
                    onChange={(v) => set("provider_id", v)}
                    options={(providerList.data ?? []).map((p) => ({
                      value: p.id,
                      label: p.name,
                      tag: p.is_enabled ? p.default_model || t("presets.noDefaultModel") : t("common.disabled"),
                      icon: <ProviderIcon vendor={p.kind === "mock" ? "mock" : p.vendor} />,
                    }))}
                  />
                </Field>
                <Field label={t("presets.model")} hint={t("presets.modelHint")}>
                  <input value={form.model} placeholder={provider?.default_model || t("presets.modelName")} onChange={(e) => set("model", e.target.value)} />
                </Field>
              </div>
              <Field label={t("presets.systemPrompt")}>
                <textarea rows={6} value={form.system_prompt} onChange={(e) => set("system_prompt", e.target.value)} />
              </Field>
            </FormSection>
            <FormSection title={t("form.tools")}>
              <Field label={t("presets.mcp")}>
                <div className="checks">
                  {(serverList.data ?? []).map((s) => (
                    <Checkbox
                      key={s.id}
                      checked={form.mcp_server_ids.includes(s.id)}
                      onChange={(on) =>
                        set("mcp_server_ids", on ? [...form.mcp_server_ids, s.id] : form.mcp_server_ids.filter((x) => x !== s.id))
                      }
                      label={
                        <>
                          <span className="mono">{s.name}</span> {!s.is_enabled && <Badge>{t("common.disabled")}</Badge>}
                        </>
                      }
                    />
                  ))}
                  {serverList.data?.length === 0 && <span className="muted">{t("presets.noMcp")}</span>}
                </div>
              </Field>
              <Field label={t("presets.groups")} hint={t("presets.groupsHint")}>
                <GroupToggles
                  value={form.builtin_groups}
                  onChange={(v) => set("builtin_groups", v)}
                  workspaceRoot={form.workspace_root ?? ""}
                  onWorkspaceRoot={(v) => set("workspace_root", v)}
                />
              </Field>
              <Field label={t("presets.skills")} hint={t("presets.skillsHint")}>
                <div className="checks">
                  {(skillList.data ?? []).map((k) => (
                    <Checkbox
                      key={k.id}
                      checked={form.skill_ids.includes(k.id)}
                      onChange={(on) => set("skill_ids", on ? [...form.skill_ids, k.id] : form.skill_ids.filter((x) => x !== k.id))}
                      label={
                        <span title={k.description}>
                          <span className="mono">/{k.name}</span>
                        </span>
                      }
                    />
                  ))}
                  {skillList.data?.length === 0 && <span className="muted">{t("skills.none")}</span>}
                </div>
              </Field>
              <Switch
                checked={form.builtin_tools}
                onChange={(v) => set("builtin_tools", v)}
                disabled={form.builtin_groups.length > 0}
                label={t("presets.legacy")}
                description={t("presets.legacyHint")}
              />
            </FormSection>
            <FormSection title={t("form.behavior")}>
              <div className="grid2">
                <Field label={t("policy.label")}>
                  <Select<ApprovalPolicy>
                    ariaLabel={t("policy.label")}
                    value={form.approval_policy}
                    onChange={(v) => set("approval_policy", v)}
                    options={APPROVAL_POLICIES.map((p) => ({ value: p.value, label: t(p.label), description: t(p.hint) }))}
                  />
                </Field>
                <Field label={t("plan.presetMode")} hint={t("plan.presetModeHint")}>
                  <SegmentedControl<SessionMode>
                    full
                    size="sm"
                    ariaLabel={t("plan.presetMode")}
                    value={form.session_mode}
                    onChange={(v) => set("session_mode", v)}
                    options={[
                      { value: "act", label: t("plan.act") },
                      { value: "plan", label: t("plan.plan") },
                    ]}
                  />
                </Field>
                <Field label={t("reasoning.label")} hint={reasoning.note ?? reasoning.description}>
                  <SegmentedControl<ReasoningEffort>
                    full
                    size="sm"
                    ariaLabel={t("reasoning.label")}
                    value={reasoning.value}
                    onChange={(v) => set("reasoning_effort", v)}
                    options={reasoning.options}
                  />
                </Field>
              </div>
              <Field label={t("visuals.label")} hint={t(`visuals.${form.visuals ?? "auto"}.hint`)}>
                <SegmentedControl<Visuals>
                  size="sm"
                  ariaLabel={t("visuals.label")}
                  value={form.visuals ?? "auto"}
                  onChange={(v) => set("visuals", v)}
                  options={VISUALS.map((v) => ({ value: v, label: t(`visuals.${v}`), title: t(`visuals.${v}.hint`) }))}
                />
              </Field>
              <Field label={t("stickers.preset.label")} hint={t("stickers.preset.hint")}>
                <SegmentedControl<"follow" | "off" | "choose">
                  size="sm"
                  ariaLabel={t("stickers.preset.label")}
                  value={form.sticker_packs == null ? "follow" : form.sticker_packs.length ? "choose" : "off"}
                  onChange={(v) => set("sticker_packs", v === "follow" ? null : v === "off" ? [] : stickerPacks.some((p) => p.ai_enabled) ? stickerPacks.filter((p) => p.ai_enabled).map((p) => p.id) : stickerPacks.slice(0, 1).map((p) => p.id))}
                  options={[
                    { value: "follow", label: t("stickers.preset.follow") },
                    { value: "off", label: t("stickers.preset.off") },
                    { value: "choose", label: t("stickers.preset.choose") },
                  ]}
                />
                {form.sticker_packs != null && form.sticker_packs.length > 0 && (
                  <div className="sticker-preset-packs">
                    {stickerPacks.map((p) => (
                      <Checkbox
                        key={p.id}
                        checked={form.sticker_packs?.includes(p.id) ?? false}
                        onChange={(on) => {
                          const cur = form.sticker_packs ?? [];
                          const next = on ? [...cur, p.id] : cur.filter((x) => x !== p.id);
                          set("sticker_packs", next.length ? next : []);
                        }}
                        label={p.name}
                      />
                    ))}
                  </div>
                )}
              </Field>
            </FormSection>
            <div className="row actions">
              <button className="primary" onClick={save}>
                {current ? t("common.save") : t("common.create")}
              </button>
              <span className="spacer" />
              {current && (
                <button className="danger-outline" onClick={() => setConfirm(true)}>
                  {t("common.delete")}
                </button>
              )}
            </div>
          </div>
        ) : (
          null
        )}
      </SplitView>
      <AnimatePresence>
        {confirm && current && (
          <ConfirmModal
            key="confirm"
            title={t("presets.deleteTitle")}
            body={<p>{t("presets.deleteBody", { name: current.name })}</p>}
            cancelLabel={t("common.keep")}
            confirmLabel={t("common.deleteConfirm")}
            onConfirm={remove}
            onClose={() => setConfirm(false)}
          />
        )}
      </AnimatePresence>
    </>
  );
}
