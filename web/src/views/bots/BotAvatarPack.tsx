import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { errorText } from "../../api";
import { avatarPacks } from "../../api/avatarPack";
import type { Preset } from "../../api/types";
import { MoonIcon, PlusIcon, Spinner, SunIcon, UploadIcon, XIcon } from "../../brand/Icons";
import { ConfirmModal, ErrorBar } from "../../components/common";
import { BotStage } from "../../components/everyday/BotStage";
import { SegmentedControl } from "../../components/ui";
import { useT, type Key } from "../../i18n";
import { acceptOf, canHavePack, CLIPS, MAX_PACK_BYTES, MAX_SLOT_BYTES, packFileUrl, SLOTS, type Clip, type PackManifest, type PackSlot } from "../../lib/avatarPack";
import { ThemeScope, useTheme, type Mode } from "../../theme/ThemeProvider";

const MB = 1024 * 1024;

/**
 * The bot editor's animated avatar (#328): a still picture and a clip for each thing the bot does,
 * uploaded one by one or as a .zip, with a preview. Its files are not part of the form: a change is
 * saved at once, and `onChanged` gets the preset the server answered with. `activated`: the bot now
 * shows its pack because of it.
 */
export function BotAvatarPack({ bot, inUse, onChanged }: { bot: Preset | null; inUse: boolean; onChanged: (saved: Preset, activated: boolean) => Promise<void> }) {
  const t = useT();
  if (bot && !canHavePack(bot.id)) return null;
  return (
    <div className="bot-pack">
      <div className="bot-pack-title">
        <b>{t("bots.pack.title")}</b>
        <p className="muted">{t(bot ? "bots.pack.hint" : "bots.pack.saveFirst")}</p>
      </div>
      {bot && <Pack key={bot.id} id={bot.id} version={bot.avatar_pack_version ?? null} inUse={inUse} onChanged={onChanged} />}
    </div>
  );
}

function Pack({ id, version, inUse, onChanged }: { id: string; version: string | null; inUse: boolean; onChanged: (saved: Preset, activated: boolean) => Promise<void> }) {
  const t = useT();
  const theme = useTheme();
  // `undefined`: not known yet.
  const [pack, setPack] = useState<{ manifest: PackManifest; version: string | null } | null>();
  const [busy, setBusy] = useState<PackSlot | "pack" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [clip, setClip] = useState<Clip>("idle");
  const [mode, setMode] = useState<Mode>(theme.mode);
  const [clearing, setClearing] = useState(false);
  const zip = useRef<HTMLInputElement>(null);

  const load = useCallback(
    async (v: string | null, signal?: AbortSignal) => {
      const manifest = await avatarPacks.manifest(id, signal);
      if (!signal?.aborted) setPack(manifest && { manifest, version: v });
    },
    [id],
  );
  useEffect(() => {
    const stop = new AbortController();
    load(version, stop.signal).catch((e) => !stop.signal.aborted && setError(errorText(e)));
    return () => stop.abort();
  }, [load, version]);

  const change = async (what: PackSlot | "pack", activates: boolean, run: () => Promise<Preset>) => {
    setBusy(what);
    setError(null);
    try {
      const saved = await run();
      // A pack that is not in use keeps no version, so its manifest is read again here.
      await Promise.all([load(saved.avatar_pack_version ?? null), onChanged(saved, activates)]);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(null);
    }
  };
  const put = (slot: PackSlot, file: File | undefined) => {
    if (!file || busy) return;
    if (file.size > MAX_SLOT_BYTES) return setError(t("bots.pack.tooLarge", { mb: MAX_SLOT_BYTES / MB }));
    void change(slot, true, () => avatarPacks.put(id, slot, file)).then(() => slot !== "anchor" && setClip(slot));
  };
  const importZip = (file: File | undefined) => {
    if (!file || busy) return;
    if (file.size > MAX_PACK_BYTES) return setError(t("bots.pack.tooLarge", { mb: MAX_PACK_BYTES / MB }));
    void change("pack", true, () => avatarPacks.importZip(id, file));
  };

  if (pack === undefined) return error ? <ErrorBar error={error} onDismiss={() => setError(null)} /> : null;
  const m = pack?.manifest;
  const fileOf = (slot: PackSlot) => (slot === "anchor" ? m?.anchor : m?.states[slot]?.media);
  const label = (slot: PackSlot) => t(`bots.pack.${slot}` as Key);

  return (
    <>
      {m && !inUse && (
        <div className="app-note" role="note">
          <span className="grow">{t("bots.pack.unused")}</span>
          <button type="button" className="btn small" disabled={!!busy} onClick={() => void change("pack", true, () => avatarPacks.patch(id, { active: true }))}>
            {t("bots.pack.use")}
          </button>
        </div>
      )}
      {m && pack && (
        <div className="bot-pack-preview">
          <ThemeScope mode={mode} className="bot-pack-surface">
            <BotStage id={id} version={pack.version} manifest={m} clip={clip} size={96} />
          </ThemeScope>
          <div className="bot-pack-controls">
            <SegmentedControl<Clip> size="sm" ariaLabel={t("bots.pack.preview")} value={clip} onChange={setClip} options={CLIPS.map((c) => ({ value: c, label: label(c) }))} />
            <div className="bot-pack-row">
              <SegmentedControl<Mode>
                size="sm"
                ariaLabel={t("bots.pack.surface")}
                value={mode}
                onChange={setMode}
                options={[
                  { value: "light", label: <SunIcon size={13} />, title: t("bots.pack.light") },
                  { value: "dark", label: <MoonIcon size={13} />, title: t("bots.pack.dark") },
                ]}
              />
              <SegmentedControl<"transparent" | "solid">
                size="sm"
                ariaLabel={t("bots.pack.framing")}
                disabled={!!busy}
                value={m.background === "transparent" ? "transparent" : "solid"}
                onChange={(background) => void change("pack", false, () => avatarPacks.patch(id, { background }))}
                options={[
                  { value: "transparent", label: t("bots.pack.transparent") },
                  { value: "solid", label: t("bots.pack.framed") },
                ]}
              />
            </div>
          </div>
        </div>
      )}
      <div className="bot-pack-slots">
        {SLOTS.map((slot) => {
          const file = fileOf(slot);
          return (
            <SlotTile
              key={slot}
              label={label(slot)}
              accept={acceptOf(slot)}
              busy={busy === slot}
              disabled={!!busy || (slot !== "anchor" && !m)}
              title={slot !== "anchor" && !m ? t("bots.pack.anchorFirst") : t("bots.pack.drop", { slot: label(slot) })}
              onFile={(f) => put(slot, f)}
              onRemove={file && slot !== "anchor" ? () => void change(slot, false, () => avatarPacks.remove(id, slot)) : undefined}
              removeLabel={t("bots.pack.remove", { slot: label(slot) })}
            >
              {file && <Thumb url={packFileUrl(id, file, pack?.version)} video={/\.(webm|mp4)$/.test(file)} />}
            </SlotTile>
          );
        })}
      </div>
      <p className="muted">{t("bots.pack.formats", { mb: MAX_SLOT_BYTES / MB })}</p>
      <div className="bot-pack-row">
        <button type="button" className="btn small" disabled={!!busy} onClick={() => zip.current?.click()}>
          {busy === "pack" ? <Spinner size={12} /> : <UploadIcon size={13} />}
          {t("bots.pack.import")}
        </button>
        {m && !m.builtin && (
          <button type="button" className="btn small ghost" disabled={!!busy} onClick={() => setClearing(true)}>
            {t("bots.pack.clear")}
          </button>
        )}
        <input
          ref={zip}
          type="file"
          hidden
          accept=".zip,application/zip"
          onChange={(e) => {
            importZip(e.target.files?.[0]);
            e.target.value = "";
          }}
        />
      </div>
      <ErrorBar error={error} onDismiss={() => setError(null)} />
      {clearing && (
        <ConfirmModal
          title={t("bots.pack.clearTitle")}
          body={t("bots.pack.clearBody")}
          confirmLabel={t("bots.pack.clear")}
          cancelLabel={t("common.cancel")}
          onConfirm={() => {
            setClearing(false);
            void change("pack", false, () => avatarPacks.clear(id));
          }}
          onClose={() => setClearing(false)}
        />
      )}
    </>
  );
}

/** A clip at rest, on its first frame: only the preview moves. */
function Thumb({ url, video }: { url: string; video: boolean }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    if (video) return;
    const img = new Image();
    img.onload = () => {
      const c = canvas.current;
      if (!c) return;
      const scale = Math.min(1, 144 / Math.max(img.naturalWidth, img.naturalHeight));
      c.width = Math.max(1, Math.round(img.naturalWidth * scale));
      c.height = Math.max(1, Math.round(img.naturalHeight * scale));
      c.getContext("2d")?.drawImage(img, 0, 0, c.width, c.height);
    };
    img.src = url;
    return () => {
      img.onload = null;
    };
  }, [url, video]);
  return video ? <video src={url} muted playsInline preload="metadata" disablePictureInPicture /> : <canvas ref={canvas} />;
}

/** One slot: click or drop to fill or replace it. */
function SlotTile({ label, title, accept, busy, disabled, onFile, onRemove, removeLabel, children }: { label: string; title: string; accept: string; busy: boolean; disabled: boolean; onFile: (f: File | undefined) => void; onRemove?: () => void; removeLabel: string; children: ReactNode }) {
  const input = useRef<HTMLInputElement>(null);
  const [over, setOver] = useState(false);
  return (
    <div className="bot-pack-slot">
      <button
        type="button"
        className={`bot-pack-tile ${over ? "over" : ""} ${children ? "filled" : ""}`}
        title={title}
        aria-label={title}
        disabled={disabled}
        onClick={() => input.current?.click()}
        onDragOver={(e) => {
          e.preventDefault();
          setOver(true);
        }}
        onDragLeave={() => setOver(false)}
        onDrop={(e) => {
          e.preventDefault();
          setOver(false);
          onFile(e.dataTransfer.files[0]);
        }}
      >
        {busy ? <Spinner size={16} /> : children || <PlusIcon size={16} />}
      </button>
      {onRemove && (
        <button type="button" className="bot-pack-remove" title={removeLabel} aria-label={removeLabel} disabled={disabled} onClick={onRemove}>
          <XIcon size={10} />
        </button>
      )}
      <span>{label}</span>
      <input
        ref={input}
        type="file"
        hidden
        accept={accept}
        onChange={(e) => {
          onFile(e.target.files?.[0]);
          e.target.value = "";
        }}
      />
    </div>
  );
}
