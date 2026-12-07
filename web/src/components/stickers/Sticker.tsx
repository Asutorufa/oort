/**
 * One sticker (#45): WebP/PNG/GIF as an image, WebM as a muted looping video, TGS (Lottie) with
 * the lazily loaded `lottie_light` player. Transparent, borderless; animated ones pause while
 * off screen. In the picker (`still`) animations rest on their first frame until hovered.
 */
import { useEffect, useRef, useState } from "react";
import { stickerUrl, type Sticker as StickerData } from "../../api/stickers";
import { useT } from "../../i18n";
import { findSticker, refreshForMissing, useStickerCatalog } from "./store";
import type { StickerRef } from "./markers";

type Lottie = typeof import("lottie-web/build/player/lottie_light").default;
type Anim = ReturnType<Lottie["loadAnimation"]>;

let lottie: Promise<Lottie> | null = null;
const loadLottie = () => (lottie ??= import("lottie-web/build/player/lottie_light").then((m) => m.default));

/** Stickers already on screen when a chat opens do not bounce; new ones do. */
let quietUntil = 0;
export const quietStickers = () => {
  quietUntil = performance.now() + 1500;
};

const tgsCache = new Map<string, Promise<unknown>>();

/** A `.tgs` file's Lottie JSON (gzip, unpacked by the browser). */
export function loadTgs(url: string): Promise<unknown> {
  let p = tgsCache.get(url);
  if (!p) {
    p = fetch(url)
      .then((r) => {
        if (!r.ok || !r.body) throw new Error(`HTTP ${r.status}`);
        return new Response(r.body.pipeThrough(new DecompressionStream("gzip"))).json();
      })
      .catch((e) => {
        tgsCache.delete(url);
        throw e;
      });
    tgsCache.set(url, p);
  }
  return p;
}

/** Whether the element is on screen (animations pause when it is not). */
function useVisible(ref: React.RefObject<HTMLElement | null>) {
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    const el = ref.current;
    if (!el || typeof IntersectionObserver === "undefined") {
      setVisible(true);
      return;
    }
    const io = new IntersectionObserver(([e]) => setVisible(e.isIntersecting), { rootMargin: "64px" });
    io.observe(el);
    return () => io.disconnect();
  }, [ref]);
  return visible;
}

/** A still TGS rests a third of the way in: frame 0 is often a wind-up (an undrawn check). */
const restFrame = (a: Anim) => Math.floor(a.totalFrames / 3);

function TgsPlayer({ url, play, label }: { url: string; play: boolean; label: string }) {
  const box = useRef<HTMLDivElement>(null);
  const anim = useRef<Anim | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let cancelled = false;
    Promise.all([loadLottie(), loadTgs(url)])
      .then(([l, data]) => {
        if (cancelled || !box.current) return;
        anim.current = l.loadAnimation({
          container: box.current,
          renderer: "svg",
          loop: true,
          autoplay: false,
          // Each player gets its own copy: lottie mutates the data it is given.
          animationData: structuredClone(data),
          rendererSettings: { preserveAspectRatio: "xMidYMid meet" },
        });
        anim.current.goToAndStop(restFrame(anim.current), true);
      })
      .catch(() => !cancelled && setFailed(true));
    return () => {
      cancelled = true;
      anim.current?.destroy();
      anim.current = null;
    };
  }, [url]);
  useEffect(() => {
    const a = anim.current;
    if (!a) return;
    if (play) a.play();
    else a.goToAndStop(restFrame(a), true);
  });
  if (failed) return <span className="sticker-fallback">{label}</span>;
  return <div ref={box} className="sticker-tgs" role="img" aria-label={label} />;
}

function Media({ s, play }: { s: StickerData; play: boolean }) {
  const url = stickerUrl(s);
  const label = [s.emoji, s.label].filter(Boolean).join(" ") || s.id;
  const video = useRef<HTMLVideoElement>(null);
  useEffect(() => {
    const v = video.current;
    if (!v) return;
    if (play) void v.play().catch(() => {});
    else {
      v.pause();
      v.currentTime = 0;
    }
  }, [play]);
  switch (s.format) {
    case "tgs":
      return <TgsPlayer url={url} play={play} label={label} />;
    case "webm":
      return (
        <video
          ref={video}
          src={url}
          className="sticker-media"
          aria-label={label}
          loop
          muted
          playsInline
          disablePictureInPicture
          preload="metadata"
        />
      );
    default:
      return <img src={url} className="sticker-media" alt={label} draggable={false} loading="lazy" decoding="async" />;
  }
}

export interface StickerViewProps extends StickerRef {
  /** Edge length in px. */
  size?: number;
  /** Rest on the first frame unless hovered (the picker). */
  still?: boolean;
  /** Play the entrance bounce (new messages). */
  bounce?: boolean;
  className?: string;
}

/** A sticker by reference; an unknown one shows as a quiet pill with its marker. */
export function StickerView({ pack, id, size = 144, still = false, bounce = false, className }: StickerViewProps) {
  const catalog = useStickerCatalog();
  const s = findSticker(catalog, { pack, id });
  const t = useT();
  const ref = useRef<HTMLDivElement>(null);
  const visible = useVisible(ref);
  const [hover, setHover] = useState(false);
  const [entering] = useState(() => bounce && performance.now() > quietUntil);
  const missing = !!catalog && !s;
  useEffect(() => {
    if (missing) refreshForMissing();
  }, [missing]);
  if (catalog && !s) {
    return (
      <span className="sticker-missing" title={t("stickers.missing")}>
        [sticker:{pack}/{id} · {t("stickers.unavailable")}]
      </span>
    );
  }
  const play = visible && (!still || hover);
  return (
    <div
      ref={ref}
      className={`sticker${entering ? " sticker-bounce" : ""}${className ? ` ${className}` : ""}`}
      style={{ width: size, height: size }}
      onPointerEnter={still ? () => setHover(true) : undefined}
      onPointerLeave={still ? () => setHover(false) : undefined}
      title={s ? [s.emoji, s.label].filter(Boolean).join(" ") : undefined}
    >
      {s && <Media s={s} play={play} />}
    </div>
  );
}

/** A sticker from its data (settings grid, picker). */
export function StickerThumb({ sticker, size = 64, still = true }: { sticker: StickerData; size?: number; still?: boolean }) {
  return <StickerView pack={sticker.pack_id} id={sticker.id} size={size} still={still} />;
}
