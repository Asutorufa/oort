/**
 * Full-size sticker preview modal (Lightbox) for Settings → Sticker packs.
 * Plays animated stickers at large size, supports background switching (checker / light / dark)
 * for inspecting transparent edges or white text, keyboard prev/next navigation, and single-item retag.
 */
import { useEffect, useState } from "react";
import { errorText } from "../../api";
import type { Sticker } from "../../api/stickers";
import { ArrowLeftIcon, ArrowRightIcon, PencilIcon, SparkIcon, Spinner, StarIcon } from "../../brand/Icons";
import { ErrorBar, Modal } from "../common";
import { useI18n } from "../../i18n";
import { StickerThumb } from "./Sticker";

type BgMode = "checker" | "light" | "dark";

export function StickerLightbox({
  stickers,
  index,
  onIndex,
  onClose,
  onEdit,
  onToggleStar,
  onRetag,
}: {
  stickers: Sticker[];
  index: number;
  onIndex: (next: number) => void;
  onClose: () => void;
  onEdit: (s: Sticker) => void;
  onToggleStar: (s: Sticker) => Promise<void>;
  onRetag?: (s: Sticker) => Promise<void>;
}) {
  const { t } = useI18n();
  const [bg, setBg] = useState<BgMode>("checker");
  const [retagging, setRetagging] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const sticker = stickers[index];
  const hasPrev = index > 0;
  const hasNext = index < stickers.length - 1;

  useEffect(() => {
    setError(null);
  }, [index]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "ArrowLeft" && hasPrev) {
        e.preventDefault();
        onIndex(index - 1);
      } else if (e.key === "ArrowRight" && hasNext) {
        e.preventDefault();
        onIndex(index + 1);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [hasPrev, hasNext, index, onIndex]);

  if (!sticker) return null;

  const title = [sticker.emoji, sticker.label].filter(Boolean).join(" ") || sticker.id;
  const subtitle = `${sticker.file} · ${sticker.format.toUpperCase()} · ${index + 1} / ${stickers.length}`;

  const runRetag = async () => {
    if (!onRetag) return;
    setRetagging(true);
    setError(null);
    try {
      await onRetag(sticker);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setRetagging(false);
    }
  };

  return (
    <Modal title={title} subtitle={subtitle} size="lg" onClose={onClose}>
      <div className="sticker-lightbox">
        <ErrorBar error={error} onDismiss={() => setError(null)} />
        <div className={`sticker-lightbox-stage bg-${bg}`}>
          <button
            type="button"
            className="icon-btn sticker-lightbox-nav prev"
            disabled={!hasPrev}
            aria-label={t("stickers.prev")}
            onClick={() => onIndex(index - 1)}
          >
            <ArrowLeftIcon size={18} />
          </button>
          <div className="sticker-lightbox-media">
            <StickerThumb key={`${sticker.pack_id}/${sticker.id}/${sticker.updated_at}`} sticker={sticker} size={320} still={false} />
          </div>
          <button
            type="button"
            className="icon-btn sticker-lightbox-nav next"
            disabled={!hasNext}
            aria-label={t("stickers.next")}
            onClick={() => onIndex(index + 1)}
          >
            <ArrowRightIcon size={18} />
          </button>
        </div>

        <div className="sticker-lightbox-bar">
          <div className="sticker-lightbox-bg" role="group" aria-label="Background">
            {(["checker", "light", "dark"] as const).map((m) => (
              <button
                key={m}
                type="button"
                className={`sticker-chip${bg === m ? " on" : ""}`}
                onClick={() => setBg(m)}
              >
                {t(m === "checker" ? "stickers.bgChecker" : m === "light" ? "stickers.bgLight" : "stickers.bgDark")}
              </button>
            ))}
          </div>
          <div className="sticker-lightbox-actions">
            <button
              type="button"
              className={`btn small${sticker.starred ? " on" : ""}`}
              onClick={() => void onToggleStar(sticker).catch((e) => setError(errorText(e)))}
            >
              <StarIcon size={13} filled={sticker.starred} />
              {sticker.starred ? t("stickers.starred") : t("stickers.star")}
            </button>
            {onRetag && (
              <button type="button" className="btn small" disabled={retagging} onClick={() => void runRetag()}>
                {retagging ? <Spinner size={13} /> : <SparkIcon size={13} />}
                {t("stickers.retagOne")}
              </button>
            )}
            <button
              type="button"
              className="btn small primary"
              onClick={() => {
                onEdit(sticker);
                onClose();
              }}
            >
              <PencilIcon size={13} />
              {t("stickers.editMeta")}
            </button>
          </div>
        </div>

        <div className="sticker-lightbox-meta">
          {sticker.text && (
            <div>
              <span className="sticker-muted">{t("stickers.field.text")}: </span>
              <span>{sticker.text}</span>
            </div>
          )}
          {sticker.when && (
            <div>
              <span className="sticker-muted">{t("stickers.field.when")}: </span>
              <span>{sticker.when}</span>
            </div>
          )}
          {sticker.mood.length > 0 && (
            <div className="sticker-moods">
              {sticker.mood.map((m, i) => (
                <span key={i} className="sticker-chip">
                  {m}
                </span>
              ))}
            </div>
          )}
        </div>
      </div>
    </Modal>
  );
}
