import { useState, type ReactNode } from "react";
import { errorText, providers as providersApi, storageSettings as storageSettingsApi } from "../../api";
import { fetchAudioCatalog, type AudioVoiceOption } from "../../api/audio";
import { MonitorIcon, MoonIcon, RefreshIcon, Spinner, StopIcon, SunIcon, VolumeIcon } from "../../brand/Icons";
import { SegmentedControl, Select, Switch } from "../../components/ui";
import { switchUiMode, useUiMode, type UiMode } from "../../lib/uiMode";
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
import { setScenePreference, useScenePreference } from "../../components/chat/scene/preference";
import { SCENES, type ScenePreference } from "../../components/chat/scene/scenes";
import { SURFACES, THEMES, useTheme, type ModePreference } from "../../theme/ThemeProvider";
import { BackupSettings } from "./BackupSettings";
import { SharedLinks } from "./SharedLinks";
import { Row } from "./Row";
import { WebSearchSettingsSection } from "./WebSearchSettings";

const MODES: { value: ModePreference; label: Key; icon: ReactNode }[] = [
  { value: "light", label: "settings.mode.light", icon: <SunIcon size={14} /> },
  { value: "dark", label: "settings.mode.dark", icon: <MoonIcon size={14} /> },
  { value: "system", label: "settings.mode.system", icon: <MonitorIcon size={14} /> },
];

/** Prioritizes STT/Whisper models near the top when listing all models from a general endpoint. */
function sortSttModels(models: string[]): string[] {
  const score = (id: string) => {
    const s = id.toLowerCase();
    if (s.includes("whisper")) return 0;
    if (s.includes("transcribe") || s.includes("stt") || s.includes("asr")) return 1;
    return 2;
  };
  return [...models].sort((a, b) => score(a) - score(b) || a.localeCompare(b));
}

/** Prioritizes zh/ja/ko/en voices near the top when listing a large voice catalog (e.g. Edge TTS). */
function sortVoiceOptions(voices: AudioVoiceOption[]): AudioVoiceOption[] {
  const rank = (v: AudioVoiceOption) => {
    const s = `${v.id} ${v.label}`.toLowerCase();
    if (s.includes("zh-") || s.startsWith("zf_") || s.startsWith("zm_")) return 0;
    if (s.includes("ja-") || s.startsWith("jf_") || s.startsWith("jm_")) return 1;
    if (s.includes("ko-")) return 2;
    if (s.includes("en-") || s.startsWith("af_") || s.startsWith("am_")) return 3;
    return 4;
  };
  return [...voices].sort((a, b) => rank(a) - rank(b) || a.id.localeCompare(b.id));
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
  const toast = useToast();
  const prefs = useVoicePrefs();
  const providersRes = useResource(providersApi.list);
  const fetchedModels = prefs.fetchedModels;
  const [fetching, setFetching] = useState(false);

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

  const onFetchModels = async () => {
    setFetching(true);
    try {
      const res = await fetchAudioCatalog({
        kind: "stt",
        providerId: !isCustom && prefs.whisperProviderId ? prefs.whisperProviderId : undefined,
        baseUrl: isCustom ? prefs.whisperBaseUrl.trim() || undefined : undefined,
        apiKey: isCustom ? prefs.whisperApiKey.trim() || undefined : undefined,
      });
      const sorted = sortSttModels(res.models);
      setVoicePrefs({
        fetchedModels: sorted,
        ...(sorted.length > 0 && !sorted.includes(prefs.whisperModel) ? { whisperModel: sorted[0] } : {}),
      });
    } catch (err) {
      toast(t("settings.audio.fetchFailed", { error: err instanceof Error ? err.message : String(err) }), "error");
    } finally {
      setFetching(false);
    }
  };

  const modelSelectOptions = [...new Set([prefs.whisperModel, ...fetchedModels].filter(Boolean))].map((m) => ({
    value: m,
    label: m,
  }));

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
              onChange={(whisperProviderId) => {
                setVoicePrefs({ whisperProviderId, fetchedModels: [] });
              }}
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
            <div className="voice-inline-row">
              {fetchedModels.length > 0 ? (
                <Select<string>
                  ariaLabel={t("settings.voice.model")}
                  className="voice-select"
                  value={prefs.whisperModel}
                  onChange={(whisperModel) => setVoicePrefs({ whisperModel })}
                  options={modelSelectOptions}
                />
              ) : (
                <input
                  type="text"
                  className="voice-input"
                  value={prefs.whisperModel}
                  placeholder="whisper-1"
                  onChange={(e) => setVoicePrefs({ whisperModel: e.target.value })}
                />
              )}
              <button type="button" className="btn small" disabled={fetching} onClick={() => void onFetchModels()}>
                {fetching ? <Spinner size={12} /> : <RefreshIcon size={12} />}
                {fetching ? t("settings.audio.fetching") : t("settings.audio.fetch")}
              </button>
            </div>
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
  const fetchedModels = prefs.fetchedModels;
  const fetchedVoices = prefs.fetchedVoices;
  const [fetching, setFetching] = useState(false);

  const compatProviders = (providersRes.data ?? []).filter(
    (p) => p.is_enabled && (p.kind === "openai" || p.kind === "openai_compatible"),
  );
  const showApi = prefs.engine === "api";
  const isCustom = prefs.providerId === CUSTOM_TTS_PROVIDER;
  const browserVoiceOptions = [
    { value: "", label: t("settings.tts.browserVoice.auto") },
    ...browserVoices.map((v) => ({ value: v.voiceURI, label: `${v.name} (${v.lang})` })),
  ];
  const selectedBrowserVoice = browserVoices.find((v) => v.voiceURI === prefs.browserVoice);
  const sampleForVoice = () => {
    const hint = (showApi ? prefs.voice : (selectedBrowserVoice?.lang ?? "")).toLowerCase();
    if (hint.startsWith("zh") || hint.startsWith("zf_") || hint.startsWith("zm_")) return "你好，这是 Oort 的语音朗读试听。";
    if (hint.startsWith("ja") || hint.startsWith("jf_") || hint.startsWith("jm_")) return "こんにちは、Oort の音声読み上げテストです。";
    if (hint.startsWith("ko")) return "안녕하세요, Oort 음성 읽기 미리듣기입니다.";
    if (hint.startsWith("en") || hint.startsWith("af_") || hint.startsWith("am_")) return "Hello! This is a voice preview for Oort.";
    return t("settings.tts.previewSample");
  };
  const onPreview = () => {
    void toggleSpeakMessage("settings-tts-preview", sampleForVoice(), (err) => {
      toast(err === "UNSUPPORTED" ? t("tts.unsupported") : t("tts.failed", { error: err }), "error");
    });
  };

  const onFetchTtsCatalog = async () => {
    setFetching(true);
    try {
      const res = await fetchAudioCatalog({
        kind: "tts",
        providerId: !isCustom && prefs.providerId ? prefs.providerId : undefined,
        baseUrl: isCustom ? prefs.baseUrl.trim() || undefined : undefined,
        apiKey: isCustom ? prefs.apiKey.trim() || undefined : undefined,
      });
      const sortedVoices = sortVoiceOptions(res.voices);
      setTtsPrefs({
        fetchedModels: res.models,
        fetchedVoices: sortedVoices,
        ...(res.models.length > 0 && !res.models.includes(prefs.model) ? { model: res.models[0] } : {}),
        ...(sortedVoices.length > 0 && !sortedVoices.some((v) => v.id === prefs.voice) ? { voice: sortedVoices[0].id } : {}),
      });
    } catch (err) {
      toast(t("settings.audio.fetchFailed", { error: err instanceof Error ? err.message : String(err) }), "error");
    } finally {
      setFetching(false);
    }
  };

  const providerOptions = [
    { value: "", label: t("settings.tts.provider.auto") },
    ...compatProviders.map((p) => ({ value: p.id, label: p.name })),
    { value: CUSTOM_TTS_PROVIDER, label: t("settings.tts.provider.custom") },
  ];

  const apiModelOptions = [...new Set([prefs.model, ...fetchedModels].filter(Boolean))].map((m) => ({
    value: m,
    label: m,
  }));

  const apiVoiceOptions = [
    ...(prefs.voice && !fetchedVoices.some((v) => v.id === prefs.voice) ? [{ value: prefs.voice, label: prefs.voice }] : []),
    ...fetchedVoices.map((v) => ({ value: v.id, label: v.label })),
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
              onChange={(providerId) => {
                setTtsPrefs({ providerId, fetchedModels: [], fetchedVoices: [] });
              }}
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
                  placeholder="http://127.0.0.1:5050/v1"
                  onChange={(e) => setTtsPrefs({ baseUrl: e.target.value })}
                />
              </Row>
              <Row title={t("settings.tts.apiKey")} hint={t("settings.tts.apiKey.desc")}>
                <input
                  type="password"
                  className="voice-input"
                  value={prefs.apiKey}
                  placeholder="your_api_key_here or env:TTS_API_KEY"
                  onChange={(e) => setTtsPrefs({ apiKey: e.target.value })}
                />
              </Row>
            </>
          )}
          <Row title={t("settings.tts.model")} hint={t("settings.tts.model.desc")}>
            <div className="voice-inline-row">
              {fetchedModels.length > 0 ? (
                <Select<string>
                  ariaLabel={t("settings.tts.model")}
                  className="voice-select"
                  value={prefs.model}
                  onChange={(model) => setTtsPrefs({ model })}
                  options={apiModelOptions}
                />
              ) : (
                <input
                  type="text"
                  className="voice-input"
                  value={prefs.model}
                  placeholder="tts-1"
                  onChange={(e) => setTtsPrefs({ model: e.target.value })}
                />
              )}
              <button type="button" className="btn small" disabled={fetching} onClick={() => void onFetchTtsCatalog()}>
                {fetching ? <Spinner size={12} /> : <RefreshIcon size={12} />}
                {fetching ? t("settings.audio.fetching") : t("settings.audio.fetch")}
              </button>
            </div>
          </Row>
          <Row title={t("settings.tts.voice")} hint={t("settings.tts.voice.desc")}>
            <div className="voice-inline-row">
              {fetchedVoices.length > 0 ? (
                <Select<string>
                  ariaLabel={t("settings.tts.voice")}
                  className="voice-select"
                  value={prefs.voice}
                  onChange={(voice) => setTtsPrefs({ voice })}
                  options={apiVoiceOptions}
                />
              ) : (
                <input
                  type="text"
                  className="voice-input"
                  value={prefs.voice}
                  placeholder="zh-CN-XiaoxiaoNeural"
                  onChange={(e) => setTtsPrefs({ voice: e.target.value })}
                />
              )}
              <button type="button" className="btn small" onClick={onPreview}>
                {previewStatus !== "idle" ? <StopIcon size={12} /> : <VolumeIcon size={13} />}
                {previewStatus !== "idle" ? t("msg.speakStop") : t("settings.tts.preview")}
              </button>
            </div>
          </Row>
        </>
      )}
    </>
  );
}

/** Storage & global FTS5 indexing scope (#231). */
function StorageSearchSection() {
  const { t } = useI18n();
  const toast = useToast();
  const { data, reload } = useResource(() => storageSettingsApi.get());
  const [busy, setBusy] = useState(false);

  const toggle = async (next: boolean) => {
    setBusy(true);
    try {
      await storageSettingsApi.update({ fts_include_tools: next });
      reload();
      toast(t("storage.ftsTools.updated"));
    } catch (e) {
      toast(t("storage.ftsTools.failed", { error: errorText(e) }));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="voice-section" aria-labelledby="storage-heading">
      <div className="voice-section-head" id="storage-heading">
        {t("storage.heading")}
      </div>
      <Row title={t("storage.ftsTools")} hint={t("storage.ftsTools.desc")}>
        <div className="row-actions" style={{ display: "flex", alignItems: "center", gap: 8 }}>
          {busy && <Spinner size={14} />}
          <Switch
            checked={data?.fts_include_tools ?? false}
            onChange={(v) => void toggle(v)}
            disabled={busy || !data}
            ariaLabel={t("storage.ftsTools")}
          />
        </div>
      </Row>
    </section>
  );
}

/** Everyday or Workbench view (#255): presentation only, approvals stay the same. */
function InterfaceModeRow() {
  const { t } = useI18n();
  const { mode } = useUiMode();
  return (
    <Row title={t("everyday.mode.label")} hint={t("everyday.mode.desc")}>
      <SegmentedControl<UiMode>
        ariaLabel={t("everyday.mode.label")}
        value={mode}
        onChange={switchUiMode}
        options={[
          { value: "everyday", label: t("everyday.mode.everyday") },
          { value: "workbench", label: t("everyday.mode.workbench") },
        ]}
      />
    </Row>
  );
}

const CHOICES: ScenePreference[] = ["off", "auto", ...SCENES.map((s) => s.id)];

/** The animated scene over the chat (#309). */
function ChatSceneRow() {
  const { t } = useI18n();
  const preference = useScenePreference();
  return (
    <Row title={t("scene.title")} hint={t("scene.desc")}>
      <div className="accent-cards" role="radiogroup" aria-label={t("scene.title")}>
        {CHOICES.map((id) => (
          <button key={id} type="button" role="radio" aria-checked={preference === id} className={`accent-card ${preference === id ? "on" : ""}`} onClick={() => setScenePreference(id)}>
            <span className={`scene-swatch ${id}`} />
            {t(`scene.${id}`)}
          </button>
        ))}
      </div>
    </Row>
  );
}

/** Language, light/dark, accent theme, chat scene, notifications, and voice I/O. */
export function GeneralSettings() {
  const { t, locale, setLocale } = useI18n();
  const { theme, modePreference, surface, setTheme, setModePreference, setSurface } = useTheme();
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
      <InterfaceModeRow />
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
      <Row title={t("settings.surface")} hint={t("settings.surface.desc")}>
        <div className="accent-cards" role="radiogroup" aria-label={t("settings.surface")}>
          {SURFACES.map((s) => (
            <button key={s.id} type="button" role="radio" aria-checked={surface === s.id} className={`accent-card ${surface === s.id ? "on" : ""}`} onClick={() => setSurface(s.id)}>
              <span className={`surface-swatch ${s.id}`} />
              {t(s.label)}
            </button>
          ))}
        </div>
      </Row>
      <ChatSceneRow />
      <NotificationRows />
      <VoiceSettingsRows />
      <TtsSettingsRows />
      <WebSearchSettingsSection />
      <StorageSearchSection />
      <SharedLinks />
      <BackupSettings />
    </div>
  );
}
