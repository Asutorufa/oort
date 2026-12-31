/** The right side of Settings → Notifications & Channels (#98): one channel. */
import { useState } from "react";
import { channels as api, EVENTS, WEB_CHANNEL, type Channel, type ChannelKind, type ChannelMode, type ChannelPatch, type NotifyScope } from "../../api/notifications";
import { SendIcon } from "../../brand/Icons";
import { useToast } from "../../components/common/Toast";
import { Checkbox, Collapse, SegmentedControl, Switch } from "../../components/ui";
import { useT } from "../../i18n";
import { parseDuration, showDuration } from "../../lib/notifyCenter";
import { AuMore } from "../automation/kit";
import { BlurInput, BrowserPopup } from "./ChannelFields";
import { ChannelPolicy } from "./ChannelPolicy";
import { SchemaConfig } from "./SchemaConfig";

export const isPluginKind = (kind: string) => kind !== WEB_CHANNEL && kind !== "loopback";

/** The plugin process behind a plugin channel, as the server sees it now. */
function RuntimeStatus({ channel }: { channel: Channel }) {
  const t = useT();
  const r = channel.runtime;
  const state = r?.state ?? (channel.enabled ? "error" : "stopped");
  const detail = r?.detail ?? (channel.enabled ? channel.health : t("ch.runtimeOff"));
  return (
    <div className="ch-field">
      <span className="ch-label-row">
        <span className="ch-label">{t("ch.runtime")}</span>
        <span className="ch-meta mono">{r ? `plugin:${r.plugin_id}` : "[[channels]]"}</span>
      </span>
      <div className="ch-runtime" role="status" aria-live="polite">
        <div className="ch-runtime-head">
          <span className="ch-runtime-name">{r?.plugin_name ?? channel.kind}</span>
          <span className={`ch-state ${state}`}>
            <span className="ch-state-dot" aria-hidden="true" />
            <span className="mono">{state}</span>
          </span>
        </div>
        {detail !== state && <p className="ch-runtime-detail mono">{detail}</p>}
        {r?.last_stderr && (
          <p className="ch-runtime-stderr mono" title={t("ch.lastStderr")}>
            <span className="ch-runtime-label">{t("ch.lastStderr")}</span> {r.last_stderr}
          </p>
        )}
      </div>
    </div>
  );
}

export function ChannelEditor({ channel, kind, onSaved, onDelete }: { channel: Channel; kind: ChannelKind | undefined; onSaved: (c: Channel) => void; onDelete: () => void }) {
  const t = useT();
  const toast = useToast();
  const web = channel.id === WEB_CHANNEL;
  const plugin = isPluginKind(channel.kind);
  const [minBad, setMinBad] = useState(false);
  const [testing, setTesting] = useState(false);

  const save = async (patch: ChannelPatch) => {
    try {
      onSaved(await api.patch(channel.id, patch));
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
    }
  };
  const rules = channel.rules;
  const caps = kind ? Object.entries(kind.capabilities).filter(([, on]) => on).map(([c]) => c).join(", ") : "";
  const bidirectional = channel.mode === "bidirectional";
  // No active plugin provides the kind any more: nothing can deliver.
  const unavailable = !web && !kind?.available;
  const capsState = !plugin ? t("ch.builtin") : unavailable ? t("ch.notAvailable") : t("ch.available");

  const unattended = (
    <div className="ch-field">
      <span className="ch-label">{t("ch.unattended")}</span>
      <div className="ch-box">
        <span>{t(rules.only_when_unattended ? "ch.switch.auto" : "ch.switch.off")}</span>
        <Switch checked={rules.only_when_unattended} onChange={(only_when_unattended) => void save({ rules: { ...rules, only_when_unattended } })} ariaLabel={t("ch.unattended")} />
      </div>
      <span className="ch-hint">{t("ch.unattendedHint")}</span>
    </div>
  );

  const scope: NotifyScope = rules.scope ?? "auto";
  const chatId = channel.config.chat_id;
  const hasChat = typeof chatId === "string" && chatId.trim() !== "";
  const scopeHint =
    scope === "auto"
      ? t(bidirectional ? "ch.scopeAutoChat" : "ch.scopeAutoSink")
      : scope === "bound"
        ? t("ch.scopeBoundHint")
        : bidirectional && !hasChat
          ? `${t("ch.scopeAllHint")} ${t("ch.scopeAllNoChat")}`
          : t("ch.scopeAllHint");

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

  return (
    <div className="ch-editor">
      <div className="ch-editor-head">
        <div>
          <div className="ch-editor-title">
            <h2>{web ? t("ch.web") : channel.name}</h2>
            <span className="ch-pill mono">{t("ch.kindPill", { kind: channel.kind })}</span>
            {plugin && (
              <span className="ch-pill neutral mono">
                [[channels]] · duplex NDJSON
                <span className="ch-pill-state"> · {channel.runtime?.state ?? (channel.enabled ? "error" : "stopped")}</span>
              </span>
            )}
          </div>
          <p className="ch-sub mono">{web ? t("ch.webSub") : t("ch.capsLine", { state: capsState, caps: caps || "—" })}</p>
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
          {t("ch.unavailable", { kind: channel.kind })}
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
          {plugin && <RuntimeStatus channel={channel} />}
          {channel.webhook_url && (
            <div className="ch-field">
              <span className="ch-label">{t("ch.webhookUrl")}</span>
              <div className="ch-box">
                <span className="mono" title={channel.webhook_url}>{channel.webhook_url}</span>
              </div>
              <span className="ch-hint">{t("ch.webhookUrlHint")}</span>
            </div>
          )}
          <SchemaConfig channel={channel} kind={kind} onSave={(config) => void save({ config })} />
        </section>
      )}

      <section className="ch-card">
        <div className="ch-card-head">
          <h3>{t("ch.rules")}</h3>
          <span className="ch-meta mono">{t("ch.events", { on: rules.events.length, all: EVENTS.length })}</span>
        </div>
        {!web && (
          <div className="ch-field ch-scope">
            <span className="ch-label">{t("ch.scope")}</span>
            <SegmentedControl<NotifyScope>
              size="sm"
              ariaLabel={t("ch.scope")}
              value={scope}
              onChange={(v) => void save({ rules: { ...rules, scope: v } })}
              options={[
                { value: "auto", label: t("ch.scopeAuto") },
                { value: "bound", label: t("ch.scopeBound") },
                { value: "all", label: t("ch.scopeAll") },
              ]}
            />
            <span className="ch-hint">{scopeHint}</span>
          </div>
        )}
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
          {web ? <BrowserPopup /> : unattended}
        </div>
        {web && <div className="ch-grid three">{unattended}</div>}
      </section>

      <Collapse open={!web && bidirectional}>
        <ChannelPolicy channel={channel} kind={kind} onSave={(chat_policy) => void save({ chat_policy })} />
      </Collapse>
    </div>
  );
}
