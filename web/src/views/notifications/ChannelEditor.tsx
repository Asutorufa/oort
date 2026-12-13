/** The right side of Settings → Notifications & Channels (#98): one channel. */
import { useEffect, useState } from "react";
import { channels as api, EVENTS, WEB_CHANNEL, type Channel, type ChannelBinding, type ChannelKind, type ChannelMode, type ChannelPatch, type DefaultApproval, type GroupPolicy } from "../../api/notifications";
import { SendIcon } from "../../brand/Icons";
import { useToast } from "../../components/common/Toast";
import { Checkbox, Collapse, SegmentedControl, Select, Switch } from "../../components/ui";
import { useT } from "../../i18n";
import { notifyPermission, setNotifyPrefs, useNotifyPrefs } from "../../lib/desktopNotify";
import { parseDuration, showDuration } from "../../lib/notifyCenter";
import { AuMore } from "../automation/kit";


/** One line, as the design shows it: `{ "endpoint": "…", "secret_ref": "••••••••" }`. */
const configText = (c: Record<string, unknown>) => (Object.keys(c).length ? JSON.stringify(c, null, 1).replace(/\n\s*/g, " ") : "{}");

/** A text field that saves when it loses focus. */
function BlurInput({ value, onSave, mono, invalid, ariaLabel, placeholder }: { value: string; onSave: (v: string) => void; mono?: boolean; invalid?: boolean; ariaLabel: string; placeholder?: string }) {
  const [text, setText] = useState(value);
  useEffect(() => setText(value), [value]);
  return (
    <input
      className={`ch-input ${mono ? "mono" : ""} ${invalid ? "invalid" : ""}`}
      value={text}
      aria-label={ariaLabel}
      placeholder={placeholder}
      onChange={(e) => setText(e.target.value)}
      onBlur={() => text !== value && onSave(text)}
      onKeyDown={(e) => e.key === "Enter" && (e.target as HTMLInputElement).blur()}
    />
  );
}

/** Browser popups for this device (`desktopNotify`), asked for on the click itself. */
function BrowserPopup() {
  const t = useT();
  const prefs = useNotifyPrefs();
  const [permission, setPermission] = useState(notifyPermission);
  const blocked = permission === "denied" || permission === "unsupported";
  const toggle = async (next: boolean) => {
    if (!next) return setNotifyPrefs({ enabled: false });
    const result = permission === "default" ? await Notification.requestPermission() : notifyPermission();
    setPermission(result);
    setNotifyPrefs({ enabled: result === "granted", scope: "hidden" });
  };
  return (
    <div className="ch-field">
      <span className="ch-label">{t("ch.browserPopup")}</span>
      <div className="ch-box">
        <span>{blocked ? t("ch.popupBlocked") : t("ch.whenUnfocused")}</span>
        <Checkbox checked={prefs.enabled && !blocked} disabled={blocked} onChange={(v) => void toggle(v)} ariaLabel={t("ch.browserPopup")} />
      </div>
    </div>
  );
}

function Bindings({ channel }: { channel: Channel }) {
  const t = useT();
  const toast = useToast();
  const [list, setList] = useState<ChannelBinding[] | null>(null);
  useEffect(() => {
    let live = true;
    api.bindings(channel.id).then((b) => live && setList(b), () => live && setList([]));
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

export function ChannelEditor({ channel, kind, onSaved, onDelete }: { channel: Channel; kind: ChannelKind | undefined; onSaved: (c: Channel) => void; onDelete: () => void }) {
  const t = useT();
  const toast = useToast();
  const web = channel.id === WEB_CHANNEL;
  const [configText_, setConfigText] = useState(configText(channel.config));
  const [configBad, setConfigBad] = useState(false);
  const [minBad, setMinBad] = useState(false);
  const [testing, setTesting] = useState(false);
  useEffect(() => {
    setConfigText(configText(channel.config));
    setConfigBad(false);
  }, [channel.id, channel.config]);

  const save = async (patch: ChannelPatch) => {
    try {
      onSaved(await api.patch(channel.id, patch));
      return true;
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
      return false;
    }
  };
  const rules = channel.rules;
  const policy = channel.chat_policy;
  const caps = kind ? Object.entries(kind.capabilities).filter(([, on]) => on).map(([c]) => c).join(", ") : "";
  const bidirectional = channel.mode === "bidirectional";
  // A plugin's `[[channels]]` kind (or one whose plugin is gone): nothing can deliver to it yet.
  const unavailable = !web && !kind?.available;

  const test = async () => {
    setTesting(true);
    try {
      const r = await api.test(channel.id);
      toast(r.ok ? t("ch.testOk") : t("ch.testFailed", { error: r.error ?? "" }), r.ok ? "ok" : "error");
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
    } finally {
      setTesting(false);
    }
  };

  const saveConfig = () => {
    let parsed: unknown;
    try {
      parsed = JSON.parse(configText_);
    } catch {
      parsed = null;
    }
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return setConfigBad(true);
    setConfigBad(false);
    if (JSON.stringify(parsed) !== JSON.stringify(channel.config)) void save({ config: parsed as Record<string, unknown> });
  };

  return (
    <div className="ch-editor">
      <div className="ch-editor-head">
        <div>
          <div className="ch-editor-title">
            <h2>{web ? t("ch.web") : channel.name}</h2>
            <span className="ch-pill mono">{t("ch.kindPill", { kind: channel.kind })}</span>
          </div>
          <p className="ch-sub mono">{web ? t("ch.webSub") : t("ch.capabilities", { caps })}</p>
        </div>
        <div className="ch-head-actions">
          <Switch checked={channel.enabled && !unavailable} disabled={unavailable} onChange={(enabled) => void save({ enabled })} ariaLabel={t("ch.enable")} />
          <button type="button" className="ch-test" disabled={testing || unavailable} onClick={() => void test()}>
            <SendIcon size={14} />
            <span>{t("ch.sendTest")}</span>
          </button>
          {!web && <AuMore entries={[{ label: t("ch.delete"), danger: true, onClick: onDelete }]} />}
        </div>
      </div>

      {unavailable && (
        <p className="ch-notice" role="status">
          {t(kind ? "ch.unavailable" : "ch.unavailableGone", { kind: channel.kind, source: kind?.source ?? "" })}
        </p>
      )}

      {!web && (
        <section className="ch-card">
          <div className="ch-card-head">
            <h3>{t("ch.modeConfig")}</h3>
            <SegmentedControl<ChannelMode>
              size="sm"
              className="ch-mode"
              ariaLabel={t("ch.modeConfig")}
              value={channel.mode}
              onChange={(mode) => void save({ mode })}
              options={[
                { value: "notify_only", label: t("ch.notifyOnly") },
                { value: "bidirectional", label: t("ch.bidirectional"), disabled: !kind?.modes.includes("bidirectional") },
              ]}
            />
          </div>
          <div className="ch-grid two">
            <label className="ch-field">
              <span className="ch-label">{t("ch.name")}</span>
              <BlurInput value={channel.name} ariaLabel={t("ch.name")} onSave={(name) => void save({ name })} />
            </label>
            <div className="ch-field">
              <span className="ch-label">{t("ch.kind")}</span>
              <div className="ch-box">
                <span className="mono">{channel.kind}</span>
                {channel.health === "healthy" ? <span className="ok mono">{t("ch.healthy")}</span> : <span className="bad mono" title={channel.health}>{channel.health}</span>}
              </div>
            </div>
          </div>
          <label className="ch-field">
            <span className="ch-label-row">
              <span className="ch-label">{t("ch.config")}</span>
              <span className="ch-meta mono">{t("ch.schemaDriven")}</span>
            </span>
            <textarea
              rows={3}
              className={`ch-textarea ${configBad ? "invalid" : ""}`}
              aria-label={t("ch.config")}
              spellCheck={false}
              value={configText_}
              onChange={(e) => setConfigText(e.target.value)}
              onBlur={saveConfig}
            />
            {configBad && <span className="ch-error">{t("ch.configInvalid")}</span>}
          </label>
        </section>
      )}

      <section className="ch-card">
        <div className="ch-card-head">
          <h3>{t("ch.rules")}</h3>
          <span className="ch-meta mono">{t("ch.events", { on: rules.events.length, all: EVENTS.length })}</span>
        </div>
        <div className="ch-grid events">
          {EVENTS.map((e) => {
            const on = rules.events.includes(e);
            const toggle = (v: boolean) => void save({ rules: { ...rules, events: v ? [...rules.events, e] : rules.events.filter((x) => x !== e) } });
            return (
              <label key={e} className="ch-event">
                <span>{e}</span>
                <Checkbox checked={on} onChange={toggle} ariaLabel={e} />
              </label>
            );
          })}
        </div>
        <div className="ch-grid three">
          <label className="ch-field">
            <span className="ch-label">{t("ch.minTurn")}</span>
            <BlurInput
              mono
              invalid={minBad}
              value={showDuration(rules.min_turn_duration_secs)}
              ariaLabel={t("ch.minTurn")}
              onSave={(v) => {
                const secs = parseDuration(v);
                setMinBad(secs === null);
                if (secs !== null) void save({ rules: { ...rules, min_turn_duration_secs: secs } });
              }}
            />
            {minBad && <span className="ch-error">{t("ch.minTurnInvalid")}</span>}
          </label>
          <label className="ch-field">
            <span className="ch-label">{t("ch.quietHours")}</span>
            <BlurInput
              mono
              value={rules.quiet_hours ?? ""}
              placeholder="23:00 – 07:30"
              ariaLabel={t("ch.quietHours")}
              onSave={(v) => void save({ rules: { ...rules, quiet_hours: v.trim() || null } })}
            />
            <span className="ch-hint">{t("ch.quietHoursHint")}</span>
          </label>
          <BrowserPopup />
        </div>
      </section>

      <Collapse open={!web && bidirectional}>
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
                onSave={(v) => void save({ chat_policy: { ...policy, allowed_senders: v.split(",").map((s) => s.trim()).filter(Boolean) } })}
              />
              <span className="ch-hint">{t("ch.allowedSendersHint")}</span>
            </label>
            <div className="ch-field">
              <span className="ch-label mono">{t("ch.groupPolicy")}</span>
              <Select<GroupPolicy>
                ariaLabel={t("ch.groupPolicy")}
                value={policy.group_policy}
                onChange={(group_policy) => void save({ chat_policy: { ...policy, group_policy } })}
                options={(["mention_only", "open", "direct_only"] as const).map((v) => ({ value: v, label: <span className="mono">{v}</span> }))}
              />
            </div>
            <div className="ch-field">
              <span className="ch-label">{t("ch.defaultApproval")}</span>
              <Select<DefaultApproval>
                ariaLabel={t("ch.defaultApproval")}
                value={policy.default_approval}
                onChange={(default_approval) => void save({ chat_policy: { ...policy, default_approval } })}
                options={(["ask_remote", "always_ask", "web_only"] as const).map((v) => ({ value: v, label: <span className="mono">{v}</span> }))}
              />
            </div>
          </div>
          <Bindings channel={channel} />
        </section>
      </Collapse>
    </div>
  );
}
