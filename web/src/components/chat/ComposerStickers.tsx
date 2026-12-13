/** The stickers waiting to be sent with the next message (#45), like the attached images. */
import { useState } from "react";
import { stickers as api, type Sticker } from "../../api/stickers";
import { XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { useToast } from "../common/Toast";
import { StickerThumb } from "../stickers/Sticker";
import { MAX_PENDING_STICKERS } from "../stickers/markers";

export function usePendingStickers() {
  const t = useT();
  const toast = useToast();
  const [pendingStickers, setPendingStickers] = useState<Sticker[]>([]);
  return {
    pendingStickers,
    add: (s: Sticker) => {
      if (pendingStickers.length >= MAX_PENDING_STICKERS) return toast(t("stickers.limit", { max: MAX_PENDING_STICKERS }), "error");
      // A copy, so that the same sticker can be there twice and still be told apart.
      setPendingStickers((cur) => [...cur, { ...s }]);
    },
    remove: (gone: Sticker[]) => setPendingStickers((cur) => cur.filter((s) => !gone.includes(s))),
  };
}

/** Counts for the picker's Recent tab; a failure there does not matter. */
export function recordStickers(sent: Sticker[]) {
  for (const s of sent) void api.recordUse(s.pack_id, s.id).catch(() => {});
}

/** Thumbnails above the textarea. */
export function StickerStrip({ items, onRemove }: { items: Sticker[]; onRemove: (s: Sticker) => void }) {
  const t = useT();
  if (!items.length) return null;
  return (
    <ul className="dock-images dock-stickers">
      {items.map((s, i) => (
        <li key={`${i}:${s.pack_id}/${s.id}`}>
          <StickerThumb sticker={s} size={48} />
          <button type="button" className="dock-thumb-remove" aria-label={t("composer.removeChip", { name: s.label || s.emoji || s.id })} onClick={() => onRemove(s)}>
            <XIcon size={10} stroke={2.4} />
          </button>
        </li>
      ))}
    </ul>
  );
}
