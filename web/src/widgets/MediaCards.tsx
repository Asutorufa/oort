/** `media_cards`: pictures with a title and a few words (people, places, works, products). */
import { motion, useReducedMotion, type Variants } from "motion/react";
import { useContext, useEffect, useMemo, useState } from "react";
import { ArrowUpRightIcon } from "../brand/Icons";
import { Lightbox, type LightboxImage } from "../components/chat/Lightbox";
import { useT } from "../i18n";
import { enter, stagger } from "../lib/motion";
import { portablePicture } from "../lib/share/pictures";
import { mediaItems, mediaLayout } from "./mediaCards";
import type { WidgetProps } from "./protocol";
import { StaticContext, WidgetCard } from "./WidgetCard";

/** In a card that is drawn as a picture: the pictures at `urls` as data URLs, `null` for one that cannot be read. */
function useCopies(urls: string[] | null): ReadonlyMap<string, string | null> {
  const [copies, setCopies] = useState<ReadonlyMap<string, string | null>>(new Map());
  useEffect(() => {
    let gone = false;
    for (const url of new Set(urls))
      void portablePicture(url).then((data) => {
        if (!gone) setCopies((c) => new Map(c).set(url, data));
      });
    return () => {
      gone = true;
    };
  }, [urls]);
  return copies;
}

const still: Variants = { hidden: { opacity: 0 }, shown: { opacity: 1 } };

export function MediaCards({ spec }: WidgetProps) {
  const t = useT();
  const picture = useContext(StaticContext);
  const reduced = useReducedMotion() ?? false;
  const layout = mediaLayout(spec.data.layout);
  const items = useMemo(() => mediaItems(spec.data.items), [spec.data.items]);
  // Images that did not load leave no broken frame behind.
  const [broken, setBroken] = useState<ReadonlySet<string>>(new Set());
  const [open, setOpen] = useState<number | null>(null);
  const wanted = useMemo(() => (picture ? items.flatMap((i) => i.image ?? []) : null), [picture, items]);
  const copies = useCopies(wanted);
  const shown = (url?: string) => !!url && !broken.has(url) && copies.get(url) !== null;
  const gallery = useMemo<LightboxImage[]>(
    () => items.flatMap((i) => (i.image && !broken.has(i.image) ? [{ url: i.image, filename: i.title }] : [])),
    [items, broken],
  );

  return (
    <WidgetCard title={spec.title} kind="media-cards">
      <motion.ul className={`mcard mcard-${layout}`} variants={stagger} data-pending={wanted?.some((url) => !copies.has(url)) || undefined}>
        {items.map((it, i) => {
          const image = shown(it.image) ? it.image : undefined;
          const overlayBadge = layout === "grid" && Boolean(image) && Boolean(it.badge);
          return (
            <motion.li key={i} className={`mcard-item ${image ? "" : "no-media"}`} variants={reduced ? still : enter}>
              {image && (
                <button
                  type="button"
                  className="mcard-media"
                  onClick={() => setOpen(gallery.findIndex((g) => g.url === image))}
                  aria-label={t("widget.media.zoom", { title: it.title })}
                >
                  <img
                    src={picture ? (copies.get(image) ?? undefined) : image}
                    alt={it.title}
                    // Out of sight, where pictures of cards are made, a lazy one never loads.
                    loading={picture ? "eager" : "lazy"}
                    decoding="async"
                    referrerPolicy="no-referrer"
                    draggable={false}
                    onError={() => setBroken((b) => new Set(b).add(image))}
                  />
                  {overlayBadge && <span className="mcard-badge-float tabular">{it.badge}</span>}
                </button>
              )}
              <div className="mcard-text">
                <div className="mcard-head">
                  {it.url ? (
                    <a className="mcard-title" href={it.url} target="_blank" rel="noreferrer noopener" title={t("widget.media.open", { title: it.title })}>
                      <span>{it.title}</span>
                      <ArrowUpRightIcon size={12} />
                    </a>
                  ) : (
                    <span className="mcard-title">{it.title}</span>
                  )}
                  {it.badge && !overlayBadge && <span className="mcard-badge tabular">{it.badge}</span>}
                </div>
                {it.subtitle && <div className="mcard-sub">{it.subtitle}</div>}
                {it.description && <p className="mcard-desc">{it.description}</p>}
              </div>
            </motion.li>
          );
        })}
      </motion.ul>
      <Lightbox images={gallery} index={open !== null && open >= 0 ? open : null} onIndex={setOpen} />
    </WidgetCard>
  );
}
