/**
 * Settings → Sticker packs (#45): import (a .zip, loose files or a Telegram set via modal),
 * switch packs on for the picker and the AI, auto-tag them with a vision model, zoom/preview
 * stickers in a lightbox, edit or re-tag each sticker, and export.
 */
import { AnimatePresence } from "motion/react";
import { useEffect, useMemo, useState } from "react";
import { errorText, providers as providersApi } from "../api";
import { modelCatalog } from "../api/modelCatalog";
import { stickers as api, type Sticker, type StickerPack } from "../api/stickers";
import type { Provider } from "../api/types";
import { AlertIcon, DownloadIcon, RefreshIcon, SparkIcon, Spinner, StarIcon, StickerIcon, UploadIcon, ZoomInIcon } from "../brand/Icons";
import { ConfirmModal, ErrorBar, Modal } from "../components/common";
import { useToast } from "../components/common/Toast";
import { Field } from "../components/forms";
import { HeaderActions, ListItem, SettingsLoading, useAutoSelect } from "../components/settings/MasterDetail";
import { StickerThumb } from "../components/stickers/Sticker";
import { StickerImportModal } from "../components/stickers/StickerImportModal";
import { StickerLightbox } from "../components/stickers/StickerLightbox";
import { refreshStickers, useStickerCatalog } from "../components/stickers/store";
import { PER_BATCH, startTagging, stopTagging, tagSingle, useTagJobs } from "../components/stickers/tagging";
import { Select, Switch } from "../components/ui";
import { href, navigate } from "../hooks/useHashRoute";
import { useResource } from "../hooks/useResource";
import { useViewport } from "../hooks/useViewport";
import { useI18n } from "../i18n";

/** Checks whether the currently chosen (provider, model) supports vision inputs. */
function useVisionSupport(chosen: Provider | undefined, modelOverride: string): boolean | null {
  const [supports, setSupports] = useState<boolean | null>(null);
  const modelId = (modelOverride.trim() || chosen?.default_model || "").trim();
  useEffect(() => {
    if (!chosen || !modelId || chosen.kind === "mock") {
      setSupports(null);
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(() => {
      modelCatalog
        .modelInfo(chosen.id, modelId)
        .then((info) => {
          if (!cancelled) setSupports(info.supports_vision ?? null);
        })
        .catch(() => {
          if (!cancelled) setSupports(null);
        });
    }, 200);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [chosen, modelId]);
  return supports;
}

function TaggingCard({
  pack,
  stickers,
  enabled,
  chosen,
  onProvider,
  model,
  onModel,
  visionSupport,
}: {
  pack: StickerPack;
  stickers: Sticker[];
  enabled: Provider[];
  chosen: Provider | undefined;
  onProvider: (id: string) => void;
  model: string;
  onModel: (m: string) => void;
  visionSupport: boolean | null;
}) {
  const { t, locale } = useI18n();
  const jobs = useTagJobs();
  const job = jobs[pack.id];
  const untagged = stickers.filter((s) => !s.tagged).length;
  const total = job?.running ? job.total : stickers.length;
  const done = job?.running ? job.done : pack.tagged_count;
  const pct = total ? Math.round((done / total) * 100) : 0;
  const run = (all: boolean) =>
    startTagging(pack.id, stickers, {
      provider_id: chosen?.id,
      model: model.trim() || undefined,
      lang: locale,
      all,
      overwrite_emoji: all,
    });

  return (
    <section className="sticker-card">
      <div className="sticker-card-head">
        <h3>{t("stickers.taggingTitle")}</h3>
        <span className="mono sticker-muted">
          {job?.running
            ? t("stickers.taggingRunning", { done, total, batch: job.batch, batches: job.batches })
            : t("stickers.taggingStatus", { done: pack.tagged_count, total: pack.sticker_count })}
        </span>
      </div>
      <div className="sticker-progress" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}>
        <span style={{ width: `${pct}%` }} />
      </div>
      <p className="sticker-muted">{t("stickers.taggingNote", { n: PER_BATCH })}</p>
      {visionSupport === false && (
        <div className="sticker-vision-warn" role="alert">
          <AlertIcon size={14} />
          <span>{t("stickers.visionWarn")}</span>
        </div>
      )}
      {job?.error && <ErrorBar error={job.error} />}
      <div className="sticker-tag-controls">
        <Select
          value={chosen?.id ?? null}
          ariaLabel={t("stickers.taggingProvider")}
          placeholder={t("stickers.taggingProvider")}
          options={enabled.map((p) => ({ value: p.id, label: p.name, description: p.default_model }))}
          onChange={onProvider}
        />
        <input
          className="mono"
          value={model}
          placeholder={chosen?.default_model ?? t("stickers.taggingModel")}
          onChange={(e) => onModel(e.target.value)}
          aria-label={t("stickers.taggingModel")}
        />
        {job?.running ? (
          <button type="button" className="btn small" onClick={() => stopTagging(pack.id)}>
            {t("stickers.taggingStop")}
          </button>
        ) : (
          <>
            <button type="button" className="btn small primary" disabled={!untagged || !chosen} onClick={() => run(false)}>
              {t("stickers.taggingRun", { count: untagged })}
            </button>
            <button type="button" className="btn small" disabled={!stickers.length || !chosen} onClick={() => run(true)}>
              {t("stickers.taggingRetag")}
            </button>
          </>
        )}
      </div>
    </section>
  );
}

interface Draft {
  emoji: string;
  label: string;
  text: string;
  mood: string;
  when: string;
}

const draftOf = (s: Sticker): Draft => ({
  emoji: s.emoji,
  label: s.label,
  text: s.text,
  mood: s.mood.join(", "),
  when: s.when,
});

function StickerEditor({
  sticker,
  onZoom,
  onRetag,
}: {
  sticker: Sticker;
  onZoom: () => void;
  onRetag?: () => Promise<void>;
}) {
  const { t } = useI18n();
  const toast = useToast();
  const [draft, setDraft] = useState<Draft>(() => draftOf(sticker));
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [retagging, setRetagging] = useState(false);
  useEffect(() => setDraft(draftOf(sticker)), [sticker]);
  const set = (k: keyof Draft, v: string) => setDraft((d) => ({ ...d, [k]: v }));

  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      await api.update(sticker.pack_id, sticker.id, {
        emoji: draft.emoji.trim(),
        label: draft.label.trim(),
        text: draft.text.trim(),
        mood: draft.mood
          .split(/[,、，\n]/)
          .map((m) => m.trim())
          .filter(Boolean),
        when: draft.when.trim(),
      });
      toast(t("stickers.saved"));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving(false);
    }
  };

  const retag = async () => {
    if (!onRetag) return;
    setRetagging(true);
    setError(null);
    try {
      await onRetag();
      toast(t("stickers.retagged"));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setRetagging(false);
    }
  };

  const moods = draft.mood
    .split(/[,、，\n]/)
    .map((m) => m.trim())
    .filter(Boolean);

  return (
    <aside className="sticker-editor">
      <div className="sticker-editor-head">
        <button type="button" className="sticker-editor-thumb" onClick={onZoom} title={t("stickers.zoom")} aria-label={t("stickers.zoom")}>
          <StickerThumb sticker={sticker} size={96} still={false} />
          <span className="sticker-editor-zoom-badge">
            <ZoomInIcon size={12} />
          </span>
        </button>
        <div className="sticker-editor-meta">
          <div className="mono">{sticker.id}</div>
          <div className="mono sticker-muted">{sticker.file}</div>
          <button
            type="button"
            className={`sticker-chip${sticker.starred ? " on" : ""}`}
            onClick={() => void api.update(sticker.pack_id, sticker.id, { starred: !sticker.starred }).catch((e) => setError(errorText(e)))}
          >
            <StarIcon size={12} filled={sticker.starred} />
            {sticker.starred ? t("stickers.starred") : t("stickers.star")}
          </button>
        </div>
      </div>
      <ErrorBar error={error} onDismiss={() => setError(null)} />
      <div className="sticker-editor-row">
        <Field label={t("stickers.field.emoji")}>
          <input value={draft.emoji} onChange={(e) => set("emoji", e.target.value)} />
        </Field>
        <Field label={t("stickers.field.label")}>
          <input value={draft.label} onChange={(e) => set("label", e.target.value)} />
        </Field>
      </div>
      <Field label={t("stickers.field.text")}>
        <input value={draft.text} onChange={(e) => set("text", e.target.value)} />
      </Field>
      <Field label={t("stickers.field.mood")} hint={t("stickers.field.moodHint")}>
        <input value={draft.mood} onChange={(e) => set("mood", e.target.value)} />
      </Field>
      {moods.length > 0 && (
        <div className="sticker-moods">
          {moods.map((m, i) => (
            <span key={i} className="sticker-chip">
              {m}
            </span>
          ))}
        </div>
      )}
      <Field label={t("stickers.field.when")} hint={t("stickers.field.whenHint")}>
        <textarea rows={3} value={draft.when} onChange={(e) => set("when", e.target.value)} />
      </Field>
      <div className="sticker-editor-actions">
        <button type="button" className="btn small primary" disabled={saving} onClick={() => void save()}>
          {t("stickers.saveMeta")}
        </button>
        {onRetag && (
          <button type="button" className="btn small" disabled={retagging} onClick={() => void retag()}>
            {retagging ? <Spinner size={13} /> : <SparkIcon size={13} />}
            {t("stickers.retagOne")}
          </button>
        )}
      </div>
    </aside>
  );
}

export function StickersView({ selected }: { selected: string | null }) {
  const { t, fmt, locale } = useI18n();
  const { isPhone } = useViewport();
  const toast = useToast();
  const catalog = useStickerCatalog();
  const packs = catalog?.packs ?? null;
  const providers = useResource(providersApi.list);
  const enabled = useMemo(() => providers.data?.filter((p) => p.is_enabled) ?? [], [providers.data]);

  const [provider, setProvider] = useState("");
  const [model, setModel] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [confirm, setConfirm] = useState(false);
  const [importOpen, setImportOpen] = useState(false);
  const [syncOpen, setSyncOpen] = useState(false);
  const [syncUrl, setSyncUrl] = useState("");
  const [syncing, setSyncing] = useState(false);
  const [editing, setEditing] = useState<string | null>(null);
  const [lightboxIdx, setLightboxIdx] = useState<number | null>(null);
  const jobs = useTagJobs();

  // Prefer the first vision-capable enabled provider when the user hasn't picked one yet.
  useEffect(() => {
    if (provider || !enabled.length) return;
    let cancelled = false;
    void (async () => {
      const checks = await Promise.all(
        enabled.map(async (p) => {
          if (p.kind === "mock" || !p.default_model.trim()) return { p, vision: null as boolean | null };
          try {
            const info = await modelCatalog.modelInfo(p.id, p.default_model.trim());
            return { p, vision: info.supports_vision ?? null };
          } catch {
            return { p, vision: null as boolean | null };
          }
        }),
      );
      if (cancelled) return;
      const best = checks.find((c) => c.vision === true) ?? checks.find((c) => c.vision !== false) ?? checks[0];
      if (best) setProvider(best.p.id);
    })();
    return () => {
      cancelled = true;
    };
  }, [enabled, provider]);

  const chosen = enabled.find((p) => p.id === provider) ?? enabled[0];
  const visionSupport = useVisionSupport(chosen, model);

  useAutoSelect("stickers", packs, selected);
  const current = packs?.find((p) => p.id === selected) ?? null;
  const list = useMemo(() => catalog?.stickers.filter((s) => s.pack_id === current?.id) ?? [], [catalog, current?.id]);
  const editingSticker = list.find((s) => s.id === editing) ?? null;
  useEffect(() => {
    setEditing(null);
    setLightboxIdx(null);
    setSyncOpen(false);
    setSyncUrl("");
  }, [current?.id]);
  useEffect(() => void refreshStickers(), []);

  const patch = async (p: StickerPack, v: { enabled?: boolean; ai_enabled?: boolean }) => {
    try {
      await api.updatePack(p.id, v);
    } catch (e) {
      setError(errorText(e));
    }
  };

  const runSync = async (p: StickerPack, url?: string) => {
    setSyncing(true);
    setError(null);
    try {
      const res = await api.syncTelegram(p.id, url ? { url } : undefined);
      setSyncOpen(false);
      setSyncUrl("");
      toast(
        res.added || res.removed
          ? t("stickers.synced", { name: res.pack.name, added: res.added, removed: res.removed })
          : t("stickers.syncUpToDate", { name: res.pack.name }),
      );
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSyncing(false);
    }
  };

  const retagOne = chosen
    ? async (s: Sticker) => {
        await tagSingle(s, {
          provider_id: chosen.id,
          model: model.trim() || undefined,
          lang: locale,
          overwrite_emoji: true,
        });
      }
    : undefined;

  const sub = (p: StickerPack) => {
    const job = jobs[p.id];
    if (job?.running) return t("stickers.subTagging", { done: job.done, total: job.total });
    const parts = [
      p.builtin ? t("stickers.builtin") : p.plugin_id ? t("stickers.fromPlugin", { id: p.plugin_id }) : null,
      t("stickers.count", { count: p.sticker_count }),
    ];
    if (!p.builtin && p.sticker_count) parts.push(t("stickers.taggedPct", { pct: fmt.percent(p.tagged_count / p.sticker_count, 0) }));
    if (!p.enabled) parts.push(t("stickers.disabled"));
    return parts.filter(Boolean).join(" · ");
  };

  return (
    <div className="stickers-page">
      <HeaderActions>
        <button type="button" className="head-action primary-action" aria-label={t("stickers.importButton")} onClick={() => setImportOpen(true)}>
          <UploadIcon size={14} />
          {isPhone ? t("common.add") : t("stickers.importButton")}
        </button>
      </HeaderActions>
      <ErrorBar error={error} onDismiss={() => setError(null)} />
      <div className={`master-detail ${current ? "has-selection" : ""}`}>
        <aside className="pane left">
          {!packs && <SettingsLoading compact />}
          <ul className="md-list">
            {(packs ?? []).map((p) => (
              <ListItem
                key={p.id}
                selected={p.id === selected}
                onSelect={() => navigate("stickers", p.id)}
                icon={<StickerIcon size={15} />}
                title={
                  <>
                    {p.name}
                    {p.ai_enabled && <span className="sticker-badge ai">{t("stickers.aiOn")}</span>}
                  </>
                }
                sub={sub(p)}
                off={p.enabled ? undefined : t("stickers.disabled")}
              />
            ))}
          </ul>
        </aside>
        <main data-pane="" className="pane detail">
          {current && (
            <div className="sticker-detail">
              <div className="sticker-detail-head">
                <div>
                  <h2>{current.name}</h2>
                  <span className="mono sticker-muted">
                    {current.builtin ? (
                      t("stickers.builtin")
                    ) : current.plugin_id ? (
                      <a href={href("plugins", current.plugin_id)}>{t("stickers.fromPlugin", { id: current.plugin_id })}</a>
                    ) : current.telegram_set ? (
                      `Telegram · ${current.telegram_set}`
                    ) : (
                      "pack.toml"
                    )}{" "}
                    · id: {current.id} · v{current.version}
                  </span>
                </div>
                <span className="spacer" />
                {!current.builtin && !current.plugin_id && (
                  <button
                    type="button"
                    className="btn small"
                    disabled={syncing}
                    onClick={() => {
                      if (current.telegram_set) {
                        void runSync(current);
                      } else {
                        setSyncUrl("");
                        setSyncOpen(true);
                      }
                    }}
                  >
                    {syncing ? <Spinner size={13} /> : <RefreshIcon size={13} />}
                    {t("stickers.sync")}
                  </button>
                )}
                <a className="btn small" href={api.exportUrl(current.id)} download>
                  <DownloadIcon size={13} />
                  {t("stickers.export")}
                </a>
                {!current.builtin && !current.plugin_id && (
                  <button type="button" className="btn small danger-outline" onClick={() => setConfirm(true)}>
                    {t("stickers.delete")}
                  </button>
                )}
              </div>
              <section className="sticker-card">
                <Switch
                  checked={current.enabled}
                  disabled={!current.available}
                  onChange={(v) => void patch(current, { enabled: v })}
                  label={t("stickers.enable")}
                  description={t(current.available ? "stickers.enableDesc" : "stickers.pluginOff")}
                />
                <Switch
                  checked={current.ai_enabled}
                  onChange={(v) => void patch(current, { ai_enabled: v })}
                  label={t("stickers.allowAi")}
                  description={t("stickers.allowAiDesc")}
                />
              </section>
              {!current.builtin && (
                <TaggingCard
                  pack={current}
                  stickers={list}
                  enabled={enabled}
                  chosen={chosen}
                  onProvider={setProvider}
                  model={model}
                  onModel={setModel}
                  visionSupport={visionSupport}
                />
              )}
              <div className={`sticker-detail-body${editingSticker ? " editing" : ""}`}>
                <div className="sticker-manage-grid">
                  {list.map((s, idx) => (
                    <div key={s.id} className={`sticker-manage-cell${s.id === editing ? " selected" : ""}`}>
                      <button
                        type="button"
                        className="sticker-manage-pick"
                        onClick={() => setEditing(s.id === editing ? null : s.id)}
                        onDoubleClick={() => setLightboxIdx(idx)}
                      >
                        <StickerThumb sticker={s} size={88} />
                        <span className="sticker-manage-caption">{[s.emoji, s.label].filter(Boolean).join(" ") || <em>{t("stickers.untagged")}</em>}</span>
                      </button>
                      <span className="sticker-format">{s.format.toUpperCase()}</span>
                      <button
                        type="button"
                        className="sticker-zoom-btn"
                        aria-label={t("stickers.zoom")}
                        title={t("stickers.zoom")}
                        onClick={() => setLightboxIdx(idx)}
                      >
                        <ZoomInIcon size={13} />
                      </button>
                      <button
                        type="button"
                        className={`sticker-star${s.starred ? " on" : ""}`}
                        aria-label={s.starred ? t("stickers.unstar") : t("stickers.star")}
                        onClick={() => void api.update(s.pack_id, s.id, { starred: !s.starred }).catch((e) => setError(errorText(e)))}
                      >
                        <StarIcon size={13} filled={s.starred} />
                      </button>
                    </div>
                  ))}
                </div>
                {editingSticker && (
                  <StickerEditor
                    key={`${editingSticker.pack_id}/${editingSticker.id}`}
                    sticker={editingSticker}
                    onZoom={() => {
                      const idx = list.findIndex((x) => x.id === editingSticker.id);
                      if (idx >= 0) setLightboxIdx(idx);
                    }}
                    onRetag={retagOne ? () => retagOne(editingSticker) : undefined}
                  />
                )}
              </div>
            </div>
          )}
        </main>
      </div>
      <AnimatePresence>
        {importOpen && (
          <StickerImportModal
            onImported={(p) => navigate("stickers", p.id)}
            onClose={() => setImportOpen(false)}
          />
        )}
        {syncOpen && current && (
          <Modal title={t("stickers.syncModalTitle")} size="sm" onClose={() => setSyncOpen(false)}>
            <div className="sticker-import-modal">
              <p className="sticker-muted">{t("stickers.syncModalHint")}</p>
              <div className="sticker-telegram-row">
                <input
                  className="mono"
                  value={syncUrl}
                  placeholder="https://t.me/addstickers/…"
                  spellCheck={false}
                  autoCapitalize="off"
                  onChange={(e) => setSyncUrl(e.target.value)}
                  onKeyDown={(e) => e.key === "Enter" && syncUrl.trim() && void runSync(current, syncUrl.trim())}
                />
                <button
                  type="button"
                  className="btn small primary"
                  disabled={syncing || !syncUrl.trim()}
                  onClick={() => void runSync(current, syncUrl.trim())}
                >
                  {syncing ? <Spinner size={13} /> : <RefreshIcon size={13} />}
                  {t("stickers.sync")}
                </button>
              </div>
            </div>
          </Modal>
        )}
        {lightboxIdx !== null && list[lightboxIdx] && (
          <StickerLightbox
            stickers={list}
            index={lightboxIdx}
            onIndex={setLightboxIdx}
            onClose={() => setLightboxIdx(null)}
            onEdit={(s) => setEditing(s.id)}
            onToggleStar={async (s) => {
              await api.update(s.pack_id, s.id, { starred: !s.starred });
            }}
            onRetag={
              retagOne
                ? async (s) => {
                    await retagOne(s);
                    toast(t("stickers.retagged"));
                  }
                : undefined
            }
          />
        )}
        {confirm && current && (
          <ConfirmModal
            title={t("stickers.deleteTitle")}
            body={t("stickers.deleteBody", { name: current.name })}
            confirmLabel={t("stickers.delete")}
            cancelLabel={t("common.cancel")}
            onClose={() => setConfirm(false)}
            onConfirm={() => {
              setConfirm(false);
              api
                .removePack(current.id)
                .then(() => navigate("stickers"))
                .catch((e) => setError(errorText(e)));
            }}
          />
        )}
      </AnimatePresence>
    </div>
  );
}
