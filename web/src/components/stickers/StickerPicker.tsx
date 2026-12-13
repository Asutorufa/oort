/**
 * The composer's sticker picker (#45): Recent, Favorites and one tab per enabled pack, plus
 * search over emoji, mood and text. A click adds the sticker to the message being written;
 * Shift + click sends it at once (as a steer while a turn runs) and leaves the draft alone.
 */
import { useEffect, useMemo, useRef, useState } from "react";
import { stickers as api, type Sticker } from "../../api/stickers";
import { SearchIcon, SettingsIcon, StickerIcon } from "../../brand/Icons";
import { navigate } from "../../hooks/useHashRoute";
import { useT } from "../../i18n";
import { StickerThumb } from "./Sticker";
import { useStickerCatalog } from "./store";

const RECENT = 24;

type Tab = "recent" | "favorites" | `pack:${string}`;

export function StickerPicker({ onPick, onClose }: { onPick: (s: Sticker, sendNow: boolean) => void; onClose: () => void }) {
  const t = useT();
  const catalog = useStickerCatalog();
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<Sticker[] | null>(null);
  const box = useRef<HTMLDivElement>(null);

  const enabled = useMemo(() => new Set(catalog?.packs.filter((p) => p.enabled).map((p) => p.id) ?? []), [catalog]);
  const usable = useMemo(() => catalog?.stickers.filter((s) => enabled.has(s.pack_id)) ?? [], [catalog, enabled]);
  const recent = useMemo(
    () =>
      usable
        .filter((s) => s.last_used_at)
        .sort((a, b) => (b.last_used_at ?? 0) - (a.last_used_at ?? 0))
        .slice(0, RECENT),
    [usable],
  );
  const favorites = useMemo(() => usable.filter((s) => s.starred), [usable]);
  const packs = catalog?.packs.filter((p) => p.enabled && p.sticker_count > 0) ?? [];
  const [tab, setTab] = useState<Tab | null>(null);
  const active: Tab = tab ?? (recent.length ? "recent" : packs[0] ? `pack:${packs[0].id}` : "recent");

  // Search runs on the server (FTS5 over emoji, label, text, mood, hints and pack names).
  useEffect(() => {
    const q = query.trim();
    if (!q) {
      setFound(null);
      return;
    }
    let stale = false;
    const timer = window.setTimeout(() => {
      api
        .search(q, 60)
        .then((r) => !stale && setFound(r))
        .catch(() => !stale && setFound([]));
    }, 160);
    return () => {
      stale = true;
      window.clearTimeout(timer);
    };
  }, [query]);

  useEffect(() => {
    const onDown = (e: PointerEvent) => {
      const el = box.current;
      if (el && !el.contains(e.target as Node) && !(e.target as Element).closest?.(".sticker-toggle")) onClose();
    };
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    document.addEventListener("pointerdown", onDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("pointerdown", onDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [onClose]);

  const shown: Sticker[] =
    found ??
    (active === "recent" ? recent : active === "favorites" ? favorites : usable.filter((s) => `pack:${s.pack_id}` === active));

  const empty = !catalog
    ? t("stickers.loading")
    : found
      ? t("stickers.noResults")
      : active === "recent"
        ? t("stickers.noRecent")
        : active === "favorites"
          ? t("stickers.noFavorites")
          : t("stickers.emptyPack");

  return (
    <div ref={box} className="sticker-picker" role="dialog" aria-label={t("stickers.picker")}>
      <label className="sticker-search">
        <SearchIcon size={14} />
        <input
          autoFocus
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={t("stickers.searchPlaceholder")}
          aria-label={t("stickers.searchPlaceholder")}
        />
        <span className="sticker-search-count mono">{shown.length}</span>
      </label>
      {!found && (
        <div className="sticker-tabs-bar">
          <div className="sticker-tabs" role="tablist">
            <button type="button" role="tab" aria-selected={active === "recent"} className={active === "recent" ? "on" : ""} onClick={() => setTab("recent")}>
              {t("stickers.recent")}
            </button>
            <button type="button" role="tab" aria-selected={active === "favorites"} className={active === "favorites" ? "on" : ""} onClick={() => setTab("favorites")}>
              {t("stickers.favorites")}
            </button>
            {packs.map((p) => {
              const k: Tab = `pack:${p.id}`;
              return (
                <button key={p.id} type="button" role="tab" aria-selected={active === k} className={active === k ? "on" : ""} onClick={() => setTab(k)} title={p.name}>
                  {p.name}
                </button>
              );
            })}
          </div>
          <button
            type="button"
            className="sticker-manage-btn"
            aria-label={t("nav.stickers")}
            title={t("nav.stickers")}
            onClick={() => {
              onClose();
              navigate("stickers");
            }}
          >
            <SettingsIcon size={14} />
          </button>
        </div>
      )}
      <div className="sticker-grid">
        {shown.length === 0 ? (
          <div className="sticker-empty">
            <StickerIcon size={20} />
            <span>{empty}</span>
          </div>
        ) : (
          shown.map((s) => (
            <button
              key={`${s.pack_id}/${s.id}`}
              type="button"
              className="sticker-cell"
              title={[s.emoji, s.label, s.text && `「${s.text}」`].filter(Boolean).join(" ")}
              onClick={(e) => onPick(s, e.shiftKey)}
            >
              <StickerThumb sticker={s} size={64} />
              <span className="sticker-cell-label">{s.label || s.emoji || s.id}</span>
            </button>
          ))
        )}
      </div>
      <div className="sticker-foot">
        <span className="sticker-foot-send">{t("stickers.footSend")}</span>
        <span className="sticker-foot-hover">{t("stickers.footHover")}</span>
      </div>
    </div>
  );
}
