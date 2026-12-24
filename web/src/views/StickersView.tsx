/**
 * Settings → Sticker packs (#45): import (a .zip, loose files or a Telegram set), switch packs
 * on for the picker and the AI, auto-tag them with a vision model, edit each sticker, export.
 */
import { AnimatePresence } from "motion/react";
import { useEffect, useMemo, useRef, useState } from "react";
import { errorText, providers as providersApi } from "../api";
import { stickers as api, type Sticker, type StickerPack } from "../api/stickers";
import { DownloadIcon, Spinner, StarIcon, StickerIcon, UploadIcon } from "../brand/Icons";
import { ConfirmModal, ErrorBar } from "../components/common";
import { useToast } from "../components/common/Toast";
import { Field } from "../components/forms";
import { HeaderActions, ListItem, SettingsLoading, useAutoSelect } from "../components/settings/MasterDetail";
import { useViewport } from "../hooks/useViewport";
import { StickerThumb } from "../components/stickers/Sticker";
import { refreshStickers, useStickerCatalog } from "../components/stickers/store";
import { PER_SHEET, startTagging, stopTagging, useTagJobs } from "../components/stickers/tagging";
import { Select, Switch } from "../components/ui";
import { href, navigate } from "../hooks/useHashRoute";
import { useResource } from "../hooks/useResource";
import { useI18n } from "../i18n";

const ACCEPT = ".zip,.png,.webp,.gif,.webm,.tgs,.toml";

function ImportPanel({ onImported }: { onImported: (p: StickerPack) => void }) {
  const { t } = useI18n();
  const toast = useToast();
  const [busy, setBusy] = useState<"files" | "telegram" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [drag, setDrag] = useState(false);
  const [url, setUrl] = useState("");
  const [tokenOpen, setTokenOpen] = useState(false);
  const [token, setToken] = useState("");
  const settings = useResource(api.settings);
  const input = useRef<HTMLInputElement>(null);

  const importFiles = async (files: File[]) => {
    if (!files.length) return;
    setBusy("files");
    setError(null);
    try {
      const pack = await api.importFiles(files);
      toast(t("stickers.imported", { name: pack.name, count: pack.sticker_count }));
      onImported(pack);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(null);
    }
  };

  const fetchTelegram = async () => {
    if (!url.trim()) return;
    setBusy("telegram");
    setError(null);
    try {
      const pack = await api.importTelegram({ url: url.trim(), token: token.trim() || undefined, save_token: !!token.trim() });
      setUrl("");
      setToken("");
      setTokenOpen(false);
      void settings.reload();
      toast(t("stickers.imported", { name: pack.name, count: pack.sticker_count }));
      onImported(pack);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(null);
    }
  };

  const saveToken = async () => {
    try {
      await api.saveSettings({ telegram_bot_token: token.trim() || null });
      setToken("");
      setTokenOpen(false);
      void settings.reload();
      toast(t("stickers.tokenSaved"));
    } catch (e) {
      setError(errorText(e));
    }
  };

  const saved = settings.data?.telegram_bot_token;

  return (
    <section className="sticker-import">
      <ErrorBar error={error} onDismiss={() => setError(null)} />
      <div className="sticker-import-grid">
        <div
          className={`sticker-drop${drag ? " drag" : ""}`}
          onDragOver={(e) => {
            e.preventDefault();
            setDrag(true);
          }}
          onDragLeave={() => setDrag(false)}
          onDrop={(e) => {
            e.preventDefault();
            setDrag(false);
            void importFiles([...e.dataTransfer.files]);
          }}
        >
          <UploadIcon size={22} />
          <strong>{t("stickers.dropTitle")}</strong>
          <span className="sticker-muted">{t("stickers.dropHint")}</span>
          <button type="button" className="btn small" disabled={busy !== null} onClick={() => input.current?.click()}>
            {busy === "files" ? <Spinner size={13} /> : null}
            {t("stickers.browse")}
          </button>
          <input
            ref={input}
            type="file"
            multiple
            accept={ACCEPT}
            hidden
            onChange={(e) => {
              void importFiles([...(e.target.files ?? [])]);
              e.target.value = "";
            }}
          />
        </div>
        <div className="sticker-telegram">
          <div className="sticker-telegram-head">
            <strong>{t("stickers.telegramTitle")}</strong>
            <span className={`sticker-badge${saved ? " ok" : ""}`}>{saved ? t("stickers.tokenSet") : t("stickers.tokenMissing")}</span>
          </div>
          <div className="sticker-telegram-row">
            <input
              className="mono"
              value={url}
              placeholder="https://t.me/addstickers/…"
              spellCheck={false}
              autoCapitalize="off"
              onChange={(e) => setUrl(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && void fetchTelegram()}
            />
            <button type="button" className="btn small primary" disabled={busy !== null || !url.trim()} onClick={() => void fetchTelegram()}>
              {busy === "telegram" ? <Spinner size={13} /> : null}
              {t("stickers.fetch")}
            </button>
          </div>
          <span className="sticker-muted">
            {t("stickers.telegramHint")} ·{" "}
            <button type="button" className="text-btn" onClick={() => setTokenOpen((o) => !o)}>
              {t("stickers.setToken")}
            </button>
          </span>
          {tokenOpen && (
            <div className="sticker-telegram-row">
              <input
                className="mono"
                type="password"
                value={token}
                placeholder={saved ?? t("stickers.tokenPlaceholder")}
                autoComplete="off"
                onChange={(e) => setToken(e.target.value)}
              />
              <button type="button" className="btn small" onClick={() => void saveToken()}>
                {token.trim() ? t("common.save") : t("stickers.forgetToken")}
              </button>
            </div>
          )}
        </div>
      </div>
    </section>
  );
}

function TaggingCard({ pack, stickers }: { pack: StickerPack; stickers: Sticker[] }) {
  const { t, locale } = useI18n();
  const jobs = useTagJobs();
  const job = jobs[pack.id];
  const providers = useResource(providersApi.list);
  const [provider, setProvider] = useState<string>("");
  const [model, setModel] = useState("");
  const enabled = providers.data?.filter((p) => p.is_enabled) ?? [];
  const chosen = enabled.find((p) => p.id === provider) ?? enabled[0];
  const untagged = stickers.filter((s) => !s.tagged).length;
  const total = job?.running ? job.total : stickers.length;
  const done = job?.running ? job.done : pack.tagged_count;
  const pct = total ? Math.round((done / total) * 100) : 0;
  const run = (all: boolean) =>
    startTagging(pack.id, stickers, { provider_id: chosen?.id, model: model.trim() || undefined, lang: locale, all });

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
      <p className="sticker-muted">{t("stickers.taggingNote", { n: PER_SHEET })}</p>
      {job?.error && <ErrorBar error={job.error} />}
      <div className="sticker-tag-controls">
        <Select
          value={chosen?.id ?? null}
          ariaLabel={t("stickers.taggingProvider")}
          placeholder={t("stickers.taggingProvider")}
          options={enabled.map((p) => ({ value: p.id, label: p.name, description: p.default_model }))}
          onChange={setProvider}
        />
        <input className="mono" value={model} placeholder={chosen?.default_model ?? t("stickers.taggingModel")} onChange={(e) => setModel(e.target.value)} aria-label={t("stickers.taggingModel")} />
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

const draftOf = (s: Sticker): Draft => ({ emoji: s.emoji, label: s.label, text: s.text, mood: s.mood.join(", "), when: s.when });

function StickerEditor({ sticker }: { sticker: Sticker }) {
  const { t } = useI18n();
  const toast = useToast();
  const [draft, setDraft] = useState<Draft>(() => draftOf(sticker));
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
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
  const moods = draft.mood
    .split(/[,、，\n]/)
    .map((m) => m.trim())
    .filter(Boolean);
  return (
    <aside className="sticker-editor">
      <div className="sticker-editor-head">
        <StickerThumb sticker={sticker} size={96} still={false} />
        <div>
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
      <button type="button" className="primary" disabled={saving} onClick={() => void save()}>
        {t("stickers.saveMeta")}
      </button>
    </aside>
  );
}

export function StickersView({ selected }: { selected: string | null }) {
  const { t, fmt } = useI18n();
  const { isPhone } = useViewport();
  const toast = useToast();
  const catalog = useStickerCatalog();
  const packs = catalog?.packs ?? null;
  const [error, setError] = useState<string | null>(null);
  const [confirm, setConfirm] = useState(false);
  const [editing, setEditing] = useState<string | null>(null);
  const jobs = useTagJobs();
  useAutoSelect("stickers", packs, selected);
  const current = packs?.find((p) => p.id === selected) ?? null;
  const list = useMemo(() => catalog?.stickers.filter((s) => s.pack_id === current?.id) ?? [], [catalog, current?.id]);
  const editingSticker = list.find((s) => s.id === editing) ?? null;
  useEffect(() => setEditing(null), [current?.id]);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => void refreshStickers(), []);

  const patch = async (p: StickerPack, v: { enabled?: boolean; ai_enabled?: boolean }) => {
    try {
      await api.updatePack(p.id, v);
    } catch (e) {
      setError(errorText(e));
    }
  };

  const sub = (p: StickerPack) => {
    const job = jobs[p.id];
    if (job?.running) return t("stickers.subTagging", { done: job.done, total: job.total });
    const parts = [p.builtin ? t("stickers.builtin") : p.plugin_id ? t("stickers.fromPlugin", { id: p.plugin_id }) : null, t("stickers.count", { count: p.sticker_count })];
    if (!p.builtin && p.sticker_count) parts.push(t("stickers.taggedPct", { pct: fmt.percent(p.tagged_count / p.sticker_count, 0) }));
    if (!p.enabled) parts.push(t("stickers.disabled"));
    return parts.filter(Boolean).join(" · ");
  };

  return (
    <div className="stickers-page">
      <HeaderActions>
        <button type="button" className="head-action primary-action" aria-label={t("stickers.importButton")} onClick={() => input.current?.click()}>
          <UploadIcon size={14} />
          {isPhone ? t("common.add") : t("stickers.importButton")}
        </button>
        <input
          ref={input}
          type="file"
          multiple
          accept={ACCEPT}
          hidden
          onChange={(e) => {
            const files = [...(e.target.files ?? [])];
            e.target.value = "";
            if (!files.length) return;
            api
              .importFiles(files)
              .then((p) => {
                toast(t("stickers.imported", { name: p.name, count: p.sticker_count }));
                navigate("stickers", p.id);
              })
              .catch((err) => setError(errorText(err)));
          }}
        />
      </HeaderActions>
      <ImportPanel onImported={(p) => navigate("stickers", p.id)} />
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
                    {current.builtin ? t("stickers.builtin") : current.plugin_id ? <a href={href("plugins", current.plugin_id)}>{t("stickers.fromPlugin", { id: current.plugin_id })}</a> : "pack.toml"} · id: {current.id} · v{current.version}
                  </span>
                </div>
                <span className="spacer" />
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
                <Switch checked={current.enabled} disabled={!current.available} onChange={(v) => void patch(current, { enabled: v })} label={t("stickers.enable")} description={t(current.available ? "stickers.enableDesc" : "stickers.pluginOff")} />
                <Switch checked={current.ai_enabled} onChange={(v) => void patch(current, { ai_enabled: v })} label={t("stickers.allowAi")} description={t("stickers.allowAiDesc")} />
              </section>
              {!current.builtin && <TaggingCard pack={current} stickers={list} />}
              <div className={`sticker-detail-body${editingSticker ? " editing" : ""}`}>
                <div className="sticker-manage-grid">
                  {list.map((s) => (
                    <div key={s.id} className={`sticker-manage-cell${s.id === editing ? " selected" : ""}`}>
                      <button type="button" className="sticker-manage-pick" onClick={() => setEditing(s.id === editing ? null : s.id)}>
                        <StickerThumb sticker={s} size={88} />
                        <span className="sticker-manage-caption">{[s.emoji, s.label].filter(Boolean).join(" ") || <em>{t("stickers.untagged")}</em>}</span>
                      </button>
                      <span className="sticker-format">{s.format.toUpperCase()}</span>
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
                {editingSticker && <StickerEditor key={`${editingSticker.pack_id}/${editingSticker.id}`} sticker={editingSticker} />}
              </div>
            </div>
          )}
        </main>
      </div>
      <AnimatePresence>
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
