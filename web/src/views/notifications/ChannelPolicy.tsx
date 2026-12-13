/** `chat_policy_json` of a bidirectional channel and the chats bound to sessions (#98). */
import { useEffect, useState } from "react";
import { presets as presetsApi, providers as providersApi } from "../../api";
import { channels as api, type Channel, type ChannelBinding, type ChatPolicy, type DefaultApproval, type GroupPolicy } from "../../api/notifications";
import { projects as projectsApi } from "../../api/projects";
import { useToast } from "../../components/common/Toast";
import { Select } from "../../components/ui";
import { useT } from "../../i18n";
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
          </div>
          <button type="button" className="ch-unbind" onClick={() => void unbind(b)}>
            {t("ch.unbind")}
          </button>
        </div>
      ))}
    </div>
  );
}

/** Presets, projects and providers `/new` may use, loaded once per editor. */
function useTargets() {
  const [targets, setTargets] = useState<{
    presets: { id: string; name: string }[];
    projects: { id: string; name: string }[];
    providers: { id: string; name: string; default_model: string }[];
  }>({ presets: [], projects: [], providers: [] });
  useEffect(() => {
    let live = true;
    Promise.all([
      presetsApi.list().catch(() => []),
      projectsApi.list().catch(() => []),
      providersApi.list().catch(() => []),
    ]).then(([presets, projects, providers]) => {
      if (live) setTargets({ presets, projects, providers: providers.filter((p) => p.is_enabled) });
    });
    return () => {
      live = false;
    };
  }, []);
  return targets;
}

export function ChannelPolicy({ channel, onSave }: { channel: Channel; onSave: (policy: ChatPolicy) => void }) {
  const t = useT();
  const policy = channel.chat_policy;
  const { presets, projects, providers } = useTargets();
  const save = (change: Partial<ChatPolicy>) => onSave({ ...policy, ...change });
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
          <span className="ch-label">{t("ch.defaultPreset")}</span>
          <Select<string>
            ariaLabel={t("ch.defaultPreset")}
            value={policy.default_preset_id ?? ""}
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
            value={policy.default_provider_id ?? ""}
            onChange={(v) => save({ default_provider_id: v || undefined })}
            options={[
              { value: "", label: t("ch.firstProvider") },
              ...providers.map((p) => ({
                value: p.id,
                label: p.default_model ? `${p.name} (${p.default_model})` : p.name,
              })),
            ]}
          />
        </div>
        <label className="ch-field">
          <span className="ch-label">{t("ch.defaultModel")}</span>
          <BlurInput
            mono
            value={policy.default_model ?? ""}
            placeholder={t("ch.defaultModelPlaceholder")}
            ariaLabel={t("ch.defaultModel")}
            onSave={(v) => save({ default_model: v.trim() || undefined })}
          />
        </label>
      </div>
      <Bindings channel={channel} />
    </section>
  );
}
