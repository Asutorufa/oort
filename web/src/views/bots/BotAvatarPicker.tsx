import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { stickers as stickersApi } from "../../api/stickers";
import type { AvatarKind } from "../../api/types";
import { ImageIcon } from "../../brand/Icons";
import { ErrorBar } from "../../components/common";
import { AVATAR_ICONS, BotAvatar, type AvatarIcon } from "../../components/everyday/BotAvatar";
import { useT } from "../../i18n";
import { acceptedImageRef, AVATAR_ACCEPT, fileToAvatar, firstGrapheme, type AvatarError } from "../../lib/avatarImage";
import { DEFAULT_MASCOT_AVATAR, MASCOT_PACK_ID, mascotAvatarUrl } from "../../lib/bots";
import { fade, snappy, tap } from "../../lib/motion";

/** The emoji offered before anything is typed. */
export const EMOJIS = ["🌿", "✨", "🔎", "✈️", "✍️", "🍳", "💰", "🎧", "🐱", "🌙"];

interface MascotPick {
  id: string;
  label: string;
  url: string;
}

const FALLBACK_MASCOT: MascotPick[] = [{ id: "idle", label: "Oort", url: DEFAULT_MASCOT_AVATAR }];

export interface Avatar {
  kind: AvatarKind;
  ref: string;
}

/**
 * The bot editor's avatar (#256): a preview that takes a dropped picture, preset and typed emoji,
 * built-in icons, and a picture from a file (cropped to a 256 px square in the browser) or a web
 * address, with a way back from the picture.
 */
export function BotAvatarPicker({ id, name, value, onChange }: { id: string; name: string; value: Avatar; onChange: (a: Avatar) => void }) {
  const t = useT();
  const reduced = useReducedMotion() ?? false;
  const file = useRef<HTMLInputElement>(null);
  const [error, setError] = useState<string | null>(null);
  const [dragging, setDragging] = useState(false);
  const [emoji, setEmoji] = useState(value.kind === "emoji" && !EMOJIS.includes(value.ref) ? value.ref : "");
  const [url, setUrl] = useState(value.kind === "image" && /^https?:/i.test(value.ref) ? value.ref : "");
  const [busy, setBusy] = useState(false);
  const [mascots, setMascots] = useState<MascotPick[]>(FALLBACK_MASCOT);
  useEffect(() => {
    let active = true;
    stickersApi
      .catalog()
      .then((c) => {
        if (!active) return;
        const list = c.stickers
          .filter((s) => s.pack_id === MASCOT_PACK_ID)
          .map((s) => ({ id: s.id, label: s.label || s.id, url: mascotAvatarUrl(s.id) }));
        if (list.length > 0) setMascots(list);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, []);
  const preview = { id, name: name || "?", display_name: name, avatar_kind: value.kind, avatar_ref: value.ref };
  const pick = (a: Avatar) => {
    setError(null);
    onChange(a);
  };

  const upload = async (f: File | undefined) => {
    if (!f) return;
    setBusy(true);
    setError(null);
    try {
      pick({ kind: "image", ref: await fileToAvatar(f) });
      setUrl("");
    } catch (e) {
      const code = (e as Error).message as AvatarError;
      setError(t(code === "type" ? "bots.avatarErr.type" : code === "too_large" ? "bots.avatarErr.tooLarge" : "bots.avatarErr.read"));
    } finally {
      setBusy(false);
    }
  };
  const applyUrl = () => {
    const ref = url.trim();
    if (!acceptedImageRef(ref)) return setError(t("bots.avatarErr.url"));
    pick({ kind: "image", ref });
  };

  return (
    <div className="bot-avatar-picker">
      <div className="bot-identity">
        <button
          type="button"
          className={`bot-avatar-drop ${dragging ? "over" : ""}`}
          title={t("bots.avatarDrop")}
          aria-label={t("bots.avatarUpload")}
          onClick={() => file.current?.click()}
          onDragOver={(e) => {
            e.preventDefault();
            setDragging(true);
          }}
          onDragLeave={() => setDragging(false)}
          onDrop={(e) => {
            e.preventDefault();
            setDragging(false);
            void upload(e.dataTransfer.files[0]);
          }}
        >
          <AnimatePresence mode="popLayout" initial={false}>
            <motion.span
              key={`${value.kind}:${value.ref.slice(0, 64)}:${value.ref.length}`}
              className="bot-avatar-preview"
              initial={reduced ? false : { opacity: 0, scale: 0.85 }}
              animate={{ opacity: 1, scale: 1, transition: snappy }}
              exit={reduced ? undefined : { opacity: 0, scale: 0.9, transition: fade }}
            >
              <BotAvatar bot={preview} size={56} />
            </motion.span>
          </AnimatePresence>
        </button>
        <div className="bot-avatar-picks" role="group" aria-label={t("bots.avatar")}>
          {mascots.map((m) => (
            <motion.button
              key={`mascot:${m.id}`}
              type="button"
              whileTap={tap}
              title={m.label}
              aria-label={m.label}
              className={`avatar-pick img ${value.kind === "image" && value.ref === m.url ? "on" : ""}`}
              onClick={() => {
                setUrl("");
                pick({ kind: "image", ref: m.url });
              }}
            >
              <img src={m.url} alt="" />
            </motion.button>
          ))}
          {EMOJIS.map((e) => (
            <motion.button key={e} type="button" whileTap={tap} className={`avatar-pick ${value.kind === "emoji" && value.ref === e ? "on" : ""}`} onClick={() => pick({ kind: "emoji", ref: e })}>
              {e}
            </motion.button>
          ))}
          <input
            className={`avatar-emoji-input ${value.kind === "emoji" && emoji && value.ref === emoji ? "on" : ""}`}
            value={emoji}
            placeholder="🙂"
            aria-label={t("bots.avatarEmoji")}
            title={t("bots.avatarEmoji")}
            onChange={(e) => {
              const one = firstGrapheme(e.target.value);
              setEmoji(one);
              if (one) pick({ kind: "emoji", ref: one });
            }}
          />
          {(Object.keys(AVATAR_ICONS) as AvatarIcon[]).map((k) => {
            const Icon = AVATAR_ICONS[k];
            return (
              <motion.button key={k} type="button" whileTap={tap} aria-label={k} className={`avatar-pick ${value.kind === "icon" && value.ref === k ? "on" : ""}`} onClick={() => pick({ kind: "icon", ref: k })}>
                <Icon size={15} />
              </motion.button>
            );
          })}
        </div>
      </div>
      <div className="bot-avatar-image">
        <motion.button type="button" className="btn small" whileTap={tap} disabled={busy} onClick={() => file.current?.click()}>
          <ImageIcon size={13} />
          {t(busy ? "bots.avatarWorking" : "bots.avatarUpload")}
        </motion.button>
        <input
          type="url"
          className="bot-avatar-url"
          value={url}
          placeholder="https://…"
          aria-label={t("bots.avatarUrl")}
          onChange={(e) => setUrl(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              applyUrl();
            }
          }}
        />
        <button type="button" className="btn small" disabled={!url.trim()} onClick={applyUrl}>
          {t("bots.avatarUseUrl")}
        </button>
        {value.kind === "image" && (
          <button
            type="button"
            className="btn small ghost"
            onClick={() => {
              setUrl("");
              pick({ kind: "emoji", ref: EMOJIS[0] });
            }}
          >
            {t("bots.avatarRemove")}
          </button>
        )}
        <input
          ref={file}
          type="file"
          hidden
          accept={AVATAR_ACCEPT}
          onChange={(e) => {
            void upload(e.target.files?.[0]);
            e.target.value = "";
          }}
        />
      </div>
      <ErrorBar error={error} onDismiss={() => setError(null)} />
    </div>
  );
}
