import { useState, type ReactNode } from "react";
import { providers as providersApi } from "../../api";
import { MonitorIcon, MoonIcon, StopIcon, SunIcon, VolumeIcon } from "../../brand/Icons";
import { SegmentedControl, Select, Switch } from "../../components/ui";
import { useResource } from "../../hooks/useResource";
import { LOCALES, useI18n, type Key, type Locale } from "../../i18n";
import { notifyPermission, setNotifyPrefs, useNotifyPrefs, type NotifyScope } from "../../lib/desktopNotify";
import {
  CUSTOM_WHISPER_PROVIDER,
  setVoicePrefs,
  useVoicePrefs,
  type VoiceEngine,
  type VoiceLanguage,
} from "../../lib/voicePrefs";
import { CUSTOM_TTS_PROVIDER, setTtsPrefs, useTtsPrefs, type TtsEngine } from "../../lib/ttsPrefs";
import { toggleSpeakMessage, useBrowserVoices, useTtsStatus } from "../../lib/ttsPlayer";
import { useToast } from "../../components/common/Toast";
import { THEMES, useTheme, type ModePreference } from "../../theme/ThemeProvider";

const MODES: { value: ModePreference; label: Key; icon: ReactNode }[] = [
  { value: "light", label: "settings.mode.light", icon: <SunIcon size={14} /> },
  { value: "dark", label: "settings.mode.dark", icon: <MoonIcon size={14} /> },
  { value: "system", label: "settings.mode.system", icon: <MonitorIcon size={14} /> },
];

function Row({ title, hint, children }: { title: string; hint: string; children: ReactNode }) {
  return (
    <div className="setting-row">
      <div className="setting-text">
        <div className="setting-title">{title}</div>
        <div className="setting-hint">{hint}</div>
      </div>
      {children}
    </div>
  );
}

/** Opt-in browser notifications; asking for permission is part of turning them on. */
function NotificationRows() {
  const { t } = useI18n();
  const prefs = useNotifyPrefs();
  const [permission, setPermission] = useState(notifyPermission);
  const on = prefs.enabled && permission === "granted";
  const toggle = async (next: boolean) => {
    if (!next) return setNotifyPrefs({ enabled: false });
    // Must be requested from the click itself.
    const result = permission === "default" ? await Notification.requestPermission() : notifyPermission();
    setPermission(result);
    setNotifyPrefs({ enabled: result === "granted" });
  };
  const problem = permission === "denied" ? "settings.notify.denied" : permission === "unsupported" ? "settings.notify.unsupported" : null;
  return (
    <>
      <Row title={t("settings.notify")} hint={t(problem ?? "settings.notify.desc")}>
        <Switch checked={on} onChange={toggle} disabled={permission === "unsupported"} ariaLabel={t("settings.notify")} />
      </Row>
      {on && (
        <Row title={t("settings.notify.scope")} hint={t("settings.notify.scope.desc")}>
          <SegmentedControl<NotifyScope>
            ariaLabel={t("settings.notify.scope")}
            value={prefs.scope}
            onChange={(scope) => setNotifyPrefs({ scope })}
            options={[
              { value: "hidden", label: t("settings.notify.scope.hidden") },
              { value: "background", label: t("settings.notify.scope.background") },
            ]}
          />
        </Row>
      )}
    </>
  );
}

/** Speech-to-Text settings: browser dictation vs Whisper-compatible server proxy. */
function VoiceSettingsRows() {
  const { t } = useI18n();
  const prefs = useVoicePrefs();
  const providersRes = useResource(providersApi.list);
  const whisperProviders = (providersRes.data ?? []).filter(
    (p) => p.is_enabled && (p.kind === "openai" || p.kind === "openai_compatible"),
  );
  const showWhisper = prefs.engine !== "browser";
  const isCustom = prefs.whisperProviderId === CUSTOM_WHISPER_PROVIDER;

  const providerOptions = [
    { value: "", label: t("settings.voice.provider.auto") },
    ...whisperProviders.map((p) => ({ value: p.id, label: p.name })),
    { value: CUSTOM_WHISPER_PROVIDER, label: t("settings.voice.provider.custom") },
  ];

  const langOptions: { value: VoiceLanguage; label: string }[] = [
    { value: "auto", label: t("settings.voice.language.auto") },
    { value: "en", label: "English" },
    { value: "ja", label: "日本語" },
    { value: "ko", label: "한국어" },
    { value: "zh", label: "中文" },
  ];

  return (
    <>
      <div className="voice-section-head">{t("settings.voice.heading")}</div>
      <Row title={t("settings.voice.engine")} hint={t("settings.voice.engine.desc")}>
        <SegmentedControl<VoiceEngine>
          ariaLabel={t("settings.voice.engine")}
          value={prefs.engine}
          onChange={(engine) => setVoicePrefs({ engine })}
          options={[
            { value: "auto", label: t("settings.voice.engine.auto") },
            { value: "browser", label: t("settings.voice.engine.browser") },
            { value: "whisper", label: t("settings.voice.engine.whisper") },
          ]}
        />
      </Row>
      <Row title={t("settings.voice.language")} hint={t("settings.voice.language.desc")}>
        <Select<VoiceLanguage>
          ariaLabel={t("settings.voice.language")}
          className="voice-select"
          value={prefs.language}
          onChange={(language) => setVoicePrefs({ language })}
          options={langOptions}
        />
      </Row>
      <Row title={t("settings.voice.autoSend")} hint={t("settings.voice.autoSend.desc")}>
        <Switch checked={prefs.autoSend} onChange={(autoSend) => setVoicePrefs({ autoSend })} ariaLabel={t("settings.voice.autoSend")} />
      </Row>
      {showWhisper && (
        <>
          <Row title={t("settings.voice.provider")} hint={t("settings.voice.provider.desc")}>
            <Select<string>
              ariaLabel={t("settings.voice.provider")}
              className="voice-select"
              value={providerOptions.some((o) => o.value === prefs.whisperProviderId) ? prefs.whisperProviderId : ""}
              onChange={(whisperProviderId) => setVoicePrefs({ whisperProviderId })}
              options={providerOptions}
            />
          </Row>
          {isCustom && (
            <>
              <Row title={t("settings.voice.baseUrl")} hint={t("settings.voice.baseUrl.desc")}>
                <input
                  type="url"
                  className="voice-input"
                  value={prefs.whisperBaseUrl}
                  placeholder="https://api.groq.com/openai/v1"
                  onChange={(e) => setVoicePrefs({ whisperBaseUrl: e.target.value })}
                />
              </Row>
              <Row title={t("settings.voice.apiKey")} hint={t("settings.voice.apiKey.desc")}>
                <input
                  type="password"
                  className="voice-input"
                  value={prefs.whisperApiKey}
                  placeholder="sk-... or env:GROQ_API_KEY"
                  onChange={(e) => setVoicePrefs({ whisperApiKey: e.target.value })}
                />
              </Row>
            </>
          )}
          <Row title={t("settings.voice.model")} hint={t("settings.voice.model.desc")}>
            <input
              type="text"
              className="voice-input"
              value={prefs.whisperModel}
              placeholder="whisper-1"
              onChange={(e) => setVoicePrefs({ whisperModel: e.target.value })}
            />
          </Row>
        </>
      )}
    </>
  );
}

const TTS_SPEEDS: { value: string; label: string }[] = [
  { value: "0.85", label: "0.85×" },
  { value: "1", label: "1.0×" },
  { value: "1.25", label: "1.25×" },
  { value: "1.5", label: "1.5×" },
];

/** Text-to-Speech settings: browser speechSynthesis vs pluggable OpenAI-compatible TTS API. */
function TtsSettingsRows() {
  const { t } = useI18n();
  const toast = useToast();
  const prefs = useTtsPrefs();
  const browserVoices = useBrowserVoices();
  const previewStatus = useTtsStatus("settings-tts-preview");
  const providersRes = useResource(providersApi.list);
  const compatProviders = (providersRes.data ?? []).filter(
    (p) => p.is_enabled && (p.kind === "openai" || p.kind === "openai_compatible"),
  );
  const showApi = prefs.engine === "api";
  const isCustom = prefs.providerId === CUSTOM_TTS_PROVIDER;
  const browserVoiceOptions = [
    { value: "", label: t("settings.tts.browserVoice.auto") },
    ...browserVoices.map((v) => ({ value: v.voiceURI, label: `${v.name} (${v.lang})` })),
  ];
  const selectedVoice = browserVoices.find((v) => v.voiceURI === prefs.browserVoice);
  const sampleForVoice = () => {
    const lang = selectedVoice?.lang.toLowerCase() ?? "";
    if (lang.startsWith("zh")) return "你好，这是 Oort 的语音朗读试听。";
    if (lang.startsWith("ja")) return "こんにちは、Oort の音声読み上げテストです。";
    if (lang.startsWith("ko")) return "안녕하세요, Oort 음성 읽기 미리듣기입니다.";
    if (lang.startsWith("en")) return "Hello! This is a voice preview for Oort.";
    return t("settings.tts.previewSample");
  };
  const onPreview = () => {
    void toggleSpeakMessage("settings-tts-preview", sampleForVoice(), (err) => {
      toast(err === "UNSUPPORTED" ? t("tts.unsupported") : t("tts.failed", { error: err }), "error");
    });
  };

  const providerOptions = [
    { value: "", label: t("settings.tts.provider.auto") },
    ...compatProviders.map((p) => ({ value: p.id, label: p.name })),
    { value: CUSTOM_TTS_PROVIDER, label: t("settings.tts.provider.custom") },
  ];

  return (
    <>
      <div className="voice-section-head">{t("settings.tts.heading")}</div>
      <Row title={t("settings.tts.engine")} hint={t("settings.tts.engine.desc")}>
        <SegmentedControl<TtsEngine>
          ariaLabel={t("settings.tts.engine")}
          value={prefs.engine}
          onChange={(engine) => setTtsPrefs({ engine })}
          options={[
            { value: "browser", label: t("settings.tts.engine.browser") },
            { value: "api", label: t("settings.tts.engine.api") },
          ]}
        />
      </Row>
      <Row title={t("settings.tts.speed")} hint={t("settings.tts.speed.desc")}>
        <SegmentedControl<string>
          ariaLabel={t("settings.tts.speed")}
          value={String(prefs.speed)}
          onChange={(v) => setTtsPrefs({ speed: Number(v) || 1.0 })}
          options={TTS_SPEEDS}
        />
      </Row>
      {!showApi && browserVoices.length > 0 && (
        <Row title={t("settings.tts.browserVoice")} hint={t("settings.tts.browserVoice.desc")}>
          <div className="voice-inline-row">
            <Select<string>
              ariaLabel={t("settings.tts.browserVoice")}
              className="voice-select"
              value={browserVoiceOptions.some((o) => o.value === prefs.browserVoice) ? prefs.browserVoice : ""}
              onChange={(browserVoice) => setTtsPrefs({ browserVoice })}
              options={browserVoiceOptions}
            />
            <button type="button" className="btn small" onClick={onPreview}>
              {previewStatus !== "idle" ? <StopIcon size={12} /> : <VolumeIcon size={13} />}
              {previewStatus !== "idle" ? t("msg.speakStop") : t("settings.tts.preview")}
            </button>
          </div>
        </Row>
      )}
      {showApi && (
        <>
          <Row title={t("settings.tts.provider")} hint={t("settings.tts.provider.desc")}>
            <Select<string>
              ariaLabel={t("settings.tts.provider")}
              className="voice-select"
              value={providerOptions.some((o) => o.value === prefs.providerId) ? prefs.providerId : ""}
              onChange={(providerId) => setTtsPrefs({ providerId })}
              options={providerOptions}
            />
          </Row>
          {isCustom && (
            <>
              <Row title={t("settings.tts.baseUrl")} hint={t("settings.tts.baseUrl.desc")}>
                <input
                  type="url"
                  className="voice-input"
                  value={prefs.baseUrl}
                  placeholder="http://localhost:8880/v1"
                  onChange={(e) => setTtsPrefs({ baseUrl: e.target.value })}
                />
              </Row>
              <Row title={t("settings.tts.apiKey")} hint={t("settings.tts.apiKey.desc")}>
                <input
                  type="password"
                  className="voice-input"
                  value={prefs.apiKey}
                  placeholder="sk-... or env:OPENAI_API_KEY"
                  onChange={(e) => setTtsPrefs({ apiKey: e.target.value })}
                />
              </Row>
            </>
          )}
          <Row title={t("settings.tts.model")} hint={t("settings.tts.model.desc")}>
            <input
              type="text"
              className="voice-input"
              value={prefs.model}
              placeholder="tts-1"
              onChange={(e) => setTtsPrefs({ model: e.target.value })}
            />
          </Row>
          <Row title={t("settings.tts.voice")} hint={t("settings.tts.voice.desc")}>
            <input
              type="text"
              className="voice-input"
              value={prefs.voice}
              placeholder="alloy"
              onChange={(e) => setTtsPrefs({ voice: e.target.value })}
            />
          </Row>
        </>
      )}
    </>
  );
}

/** Language, light/dark, accent theme, notifications, and voice I/O. */
export function GeneralSettings() {
  const { t, locale, setLocale } = useI18n();
  const { theme, modePreference, setTheme, setModePreference } = useTheme();
  return (
    <div className="setting-rows">
      <Row title={t("settings.language")} hint={t("settings.language.desc")}>
        <SegmentedControl<Locale>
          ariaLabel={t("settings.language")}
          value={locale}
          onChange={setLocale}
          options={["ja", "en", "ko"].map((id) => {
            const l = LOCALES.find((x) => x.id === id)!;
            return { value: l.id, label: <span lang={l.id}>{l.native}</span> };
          })}
        />
      </Row>
      <Row title={t("settings.mode")} hint={t("settings.mode.desc")}>
        <SegmentedControl<ModePreference>
          ariaLabel={t("settings.mode")}
          value={modePreference}
          onChange={setModePreference}
          options={MODES.map((m) => ({
            value: m.value,
            label: (
              <>
                {m.icon}
                {t(m.label)}
              </>
            ),
          }))}
        />
      </Row>
      <Row title={t("settings.accent")} hint={t("settings.accent.desc")}>
        <div className="accent-cards" role="radiogroup" aria-label={t("settings.accent")}>
          {THEMES.map((th) => (
            <button key={th.id} type="button" role="radio" aria-checked={theme === th.id} className={`accent-card ${theme === th.id ? "on" : ""}`} onClick={() => setTheme(th.id)}>
              <span className={`accent-swatch ${th.id}`} />
              {t(th.label)}
            </button>
          ))}
        </div>
      </Row>
      <NotificationRows />
      <VoiceSettingsRows />
      <TtsSettingsRows />
    </div>
  );
}
