/** `chat_policy_json` of a bidirectional channel and the chats bound to sessions (#98). */
import { useEffect, useState } from "react";
import { presets as presetsApi, providers as providersApi } from "../../api";
import { channels as api, type AutoSwitch, type Channel, type ChannelBinding, type ChannelKind, type ChatPolicy, type DefaultApproval, type GroupPolicy, type StreamMode, type VoiceReplies } from "../../api/notifications";
import { acp as acpApi } from "../../api/acp";
import { projects as projectsApi } from "../../api/projects";
import { useToast } from "../../components/common/Toast";
import { Combobox, Select } from "../../components/ui";
import { useT } from "../../i18n";
import { modelList } from "../../lib/modelList";
import { BlurInput } from "./ChannelFields";

function Bindings({ channel }: { channel: Channel }) {
  const t = useT();
  const toast = useToast();
  const [list, setList] = useState<ChannelBinding[] | null>(null);
  useEffect(() => {
    let live = true;
    api.bindings(channel.id).then(
      (b) => live && setList(b),
      () => live && setList([]),
    );
    return () => {
      live = false;
    };
  }, [channel.id, channel.binding_count, channel.updated_at]);
  const unbind = async (b: ChannelBinding) => {
    try {
      await api.unbind(channel.id, b.id);
      setList((l) => l?.filter((x) => x.id !== b.id) ?? null);
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
    }
  };
  if (!list) return null;
  return (
    <div className="ch-bindings">
      {list.length === 0 && <p className="ch-hint">{t("ch.noBindings")}</p>}
      {list.map((b) => (
        <div key={b.id} className="ch-binding">
          <div className="ch-binding-main">
            <span className="mono" title={b.session_id}>
              {`chat:${b.external_chat_id}${b.external_thread_id ? ` · thread:${b.external_thread_id}` : ""} → ${b.session_id.slice(0, 8)}`}
            </span>
            <span className="ch-pill">{t("ch.bound")}</span>
            {b.is_direct === null && (
              <span className="ch-pill neutral" title={t("outreach.directUnknownHint")}>
                {t("outreach.directUnknown")}
              </span>
            )}
          </div>
          <button type="button" className="ch-unbind" onClick={() => void unbind(b)}>
            {t("ch.unbind")}
          </button>
        </div>
      ))}
      {list.some((b) => b.is_direct === null) && <p className="ch-hint">{t("outreach.directUnknownHint")}</p>}
    </div>
  );
}

/** Presets, projects and providers `/new` may use, loaded once per editor. */
function useTargets() {
  const [targets, setTargets] = useState<{
    presets: { id: string; name: string; provider_id: string }[];
    projects: { id: string; name: string; default_preset_id?: string | null; default_provider_id?: string | null }[];
    providers: { id: string; name: string; default_model: string }[];
    agents: { id: string; name: string; protocol: string }[];
  }>({ presets: [], projects: [], providers: [], agents: [] });
  useEffect(() => {
    let live = true;
    Promise.all([
      presetsApi.list().catch(() => []),
      projectsApi.list().catch(() => []),
      providersApi.list().catch(() => []),
      acpApi.list().catch(() => []),
    ]).then(([presets, projects, providers, agents]) => {
      if (live)
        setTargets({
          presets,
          projects,
          providers: providers.filter((p) => p.is_enabled),
          agents: agents.map((a) => ({ id: a.id, name: a.name, protocol: a.options.protocol ?? "acp" })),
        });
    });
    return () => {
      live = false;
    };
  }, []);
  return targets;
}

export function ChannelPolicy({ channel, kind, onSave }: { channel: Channel; kind: ChannelKind | undefined; onSave: (policy: ChatPolicy) => void }) {
  const t = useT();
  const policy = channel.chat_policy;
  const { presets, projects, providers, agents } = useTargets();
  // `/new` on an external agent: it brings its own model, and a preset does not apply.
  const agent = agents.find((a) => a.id === policy.default_agent_id);
  const onAgent = !!policy.default_agent_id;
  const save = (change: Partial<ChatPolicy>) => onSave({ ...policy, ...change });
  const selectedPreset = presets.find((p) => p.id === policy.default_preset_id);
  const selectedProject = projects.find((p) => p.id === policy.default_project_id);
  const projectPreset = presets.find((p) => p.id === selectedProject?.default_preset_id);
  const effectiveProviderId =
    (onAgent ? "" : policy.default_provider_id) ||
    selectedPreset?.provider_id ||
    projectPreset?.provider_id ||
    selectedProject?.default_provider_id ||
    "";
  const effectiveProvider = providers.find((p) => p.id === effectiveProviderId);
  const [models, setModels] = useState<string[]>([]);
  useEffect(() => {
    setModels([]);
    if (!effectiveProviderId) return;
    let live = true;
    modelList(effectiveProviderId).then(
      (m) => live && setModels(m),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [effectiveProviderId]);
  const [modelDraft, setModelDraft] = useState(policy.default_model ?? "");
  useEffect(() => {
    setModelDraft(policy.default_model ?? "");
  }, [policy.default_model]);
  const commitModel = (v: string) => {
    const next = v.trim() || undefined;
    if (next !== (policy.default_model || undefined)) save({ default_model: next });
  };
  return (
    <section className="ch-card">
      <div className="ch-card-head">
        <h3>{t("ch.policy")}</h3>
        <span className="ch-meta mono">chat_policy_json</span>
      </div>
      <div className="ch-grid three">
        <label className="ch-field">
          <span className="ch-label mono">{t("ch.allowedSenders")}</span>
          <BlurInput
            mono
            value={policy.allowed_senders.join(", ")}
            placeholder="usr_admin, usr_dev1"
            ariaLabel={t("ch.allowedSenders")}
            onSave={(v) =>
              save({
                allowed_senders: v
                  .split(",")
                  .map((s) => s.trim())
                  .filter(Boolean),
              })
            }
          />
          <span className="ch-hint">{t("ch.allowedSendersHint")}</span>
        </label>
        <div className="ch-field">
          <span className="ch-label mono">{t("ch.groupPolicy")}</span>
          <Select<GroupPolicy>
            ariaLabel={t("ch.groupPolicy")}
            value={policy.group_policy}
            onChange={(group_policy) => save({ group_policy })}
            options={(["mention_only", "open", "direct_only"] as const).map((v) => ({ value: v, label: <span className="mono">{v}</span> }))}
          />
        </div>
        <div className="ch-field">
          <span className="ch-label">{t("ch.defaultApproval")}</span>
          <Select<DefaultApproval>
            ariaLabel={t("ch.defaultApproval")}
            value={policy.default_approval}
            onChange={(default_approval) => save({ default_approval })}
            options={(["ask_remote", "always_ask", "web_only"] as const).map((v) => ({ value: v, label: <span className="mono">{v}</span> }))}
          />
        </div>
      </div>
      <div className="ch-grid two">
        <div className="ch-field">
          <span className="ch-label">{t("ch.streamMode")}</span>
          <Select<StreamMode>
            ariaLabel={t("ch.streamMode")}
            value={policy.stream_mode ?? "auto"}
            onChange={(stream_mode) => save({ stream_mode })}
            options={(["auto", "edit", "off"] as const).map((v) => ({ value: v, label: t(`ch.stream.${v}`) }))}
          />
          <span className="ch-hint">{t("ch.streamHint")}</span>
        </div>
        <label className="ch-field">
          <span className="ch-label">{t("ch.streamInterval")}</span>
          <BlurInput
            mono
            value={String(policy.stream_interval_ms ?? 1000)}
            invalid={policy.stream_interval_ms != null && (policy.stream_interval_ms < 300 || policy.stream_interval_ms > 60000)}
            ariaLabel={t("ch.streamInterval")}
            onSave={(v) => {
              const ms = Math.round(Number(v));
              save({ stream_interval_ms: Number.isFinite(ms) && v.trim() ? Math.min(60000, Math.max(300, ms)) : undefined });
            }}
          />
          <span className="ch-hint">{t("ch.streamIntervalHint")}</span>
        </label>
      </div>
      {(kind?.capabilities.reactions || kind?.capabilities.voice) && (
        <div className="ch-grid three">
          {kind.capabilities.reactions && (
            <div className="ch-field">
              <span className="ch-label">{t("ch.ackReactions")}</span>
              <Select<AutoSwitch>
                ariaLabel={t("ch.ackReactions")}
                value={policy.ack_reactions ?? "auto"}
                onChange={(ack_reactions) => save({ ack_reactions })}
                options={(["auto", "off"] as const).map((v) => ({ value: v, label: t(`ch.switch.${v}`) }))}
              />
              <span className="ch-hint">{t("ch.ackReactionsHint")}</span>
            </div>
          )}
          {kind.capabilities.voice && (
            <>
              <div className="ch-field">
                <span className="ch-label">{t("ch.voiceInput")}</span>
                <Select<AutoSwitch>
                  ariaLabel={t("ch.voiceInput")}
                  value={policy.voice_input ?? "auto"}
                  onChange={(voice_input) => save({ voice_input })}
                  options={(["auto", "off"] as const).map((v) => ({ value: v, label: t(`ch.switch.${v}`) }))}
                />
                <span className="ch-hint">{t("ch.voiceInputHint")}</span>
              </div>
              <div className="ch-field">
                <span className="ch-label">{t("ch.voiceReplies")}</span>
                <Select<VoiceReplies>
                  ariaLabel={t("ch.voiceReplies")}
                  value={policy.voice_replies ?? "off"}
                  onChange={(voice_replies) => save({ voice_replies })}
                  options={(["off", "voice", "always"] as const).map((v) => ({ value: v, label: t(`ch.voiceReplies.${v}`) }))}
                />
                <span className="ch-hint">{t("ch.voiceRepliesHint")}</span>
              </div>
            </>
          )}
        </div>
      )}
      <div className="ch-grid two">
        <div className="ch-field">
          <span className="ch-label">{t("ch.defaultPreset")}</span>
          <Select<string>
            ariaLabel={t("ch.defaultPreset")}
            value={policy.default_preset_id ?? ""}
            disabled={onAgent}
            onChange={(v) => save({ default_preset_id: v || undefined })}
            options={[{ value: "", label: t("ch.firstProvider") }, ...presets.map((p) => ({ value: p.id, label: p.name }))]}
          />
        </div>
        <div className="ch-field">
          <span className="ch-label">{t("ch.defaultProject")}</span>
          <Select<string>
            ariaLabel={t("ch.defaultProject")}
            value={policy.default_project_id ?? ""}
            onChange={(v) => save({ default_project_id: v || undefined })}
            options={[{ value: "", label: t("ch.noProject") }, ...projects.map((p) => ({ value: p.id, label: p.name }))]}
          />
        </div>
      </div>
      <div className="ch-grid two">
        <div className="ch-field">
          <span className="ch-label">{t("ch.defaultProvider")}</span>
          <Select<string>
            ariaLabel={t("ch.defaultProvider")}
            value={onAgent ? `agent:${policy.default_agent_id}` : (policy.default_provider_id ?? "")}
            onChange={(v) =>
              save(
                v.startsWith("agent:")
                  ? { default_agent_id: v.slice(6), default_provider_id: undefined, default_model: undefined }
                  : { default_agent_id: undefined, default_provider_id: v || undefined, default_model: undefined },
              )
            }
            options={[
              { value: "", label: t("ch.firstProvider") },
              ...providers.map((p) => ({
                value: p.id,
                label: p.default_model ? `${p.name} (${p.default_model})` : p.name,
              })),
              ...agents.map((a) => ({
                value: `agent:${a.id}`,
                label: t(a.protocol === "codex_app_server" ? "ch.agentCodex" : "ch.agentAcp", { name: a.name }),
              })),
              // An agent that was deleted stays visible until another choice is made.
              ...(onAgent && !agent ? [{ value: `agent:${policy.default_agent_id}`, label: t("ch.agentGone") }] : []),
            ]}
          />
        </div>
        <div
          className="ch-field"
          onBlur={(e) => {
            if (!e.currentTarget.contains(e.relatedTarget as Node | null)) commitModel(modelDraft);
          }}
        >
          <span className="ch-label">{t("ch.defaultModel")}</span>
          {onAgent ? (
            <div className="ch-box">
              <span className="ch-hint">{t("ch.agentModel")}</span>
            </div>
          ) : (
            <Combobox
              className="mono"
              ariaLabel={t("ch.defaultModel")}
              value={modelDraft}
              options={models}
              placeholder={effectiveProvider?.default_model || t("ch.defaultModelPlaceholder")}
              onChange={(v) => {
                setModelDraft(v);
                if (models.includes(v)) commitModel(v);
              }}
            />
          )}
        </div>
      </div>
      <Bindings channel={channel} />
    </section>
  );
}
