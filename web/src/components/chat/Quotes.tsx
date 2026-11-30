import { AnimatePresence, motion } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { collapse } from "../../lib/motion";
import { quoteLang, type Quote } from "../../lib/quote";
import { Markdown } from "./LazyMarkdown";

const preview = (text: string) => text.replace(/^`{3,}[^\n]*\n?/gm, "").trim();

/** Queued quotes above the textarea. */
export function QuoteBar({ quotes, onRemove }: { quotes: Quote[]; onRemove: (id: number) => void }) {
  const t = useT();
  return (
    <AnimatePresence initial={false}>
      {quotes.length > 0 && (
        <motion.ul key="quotes" className="quote-bar" variants={collapse} initial="closed" animate="open" exit="closed">
          {quotes.map((q) => {
            const lang = quoteLang(q.text);
            return (
              <li key={q.id}>
                {lang !== null && <span className="quote-source">{lang || t("quote.code")}</span>}
                <span className={`quote-preview ${lang !== null ? "code" : ""}`}>{preview(q.text)}</span>
                <button type="button" aria-label={t("quote.remove")} title={t("quote.remove")} onClick={() => onRemove(q.id)}>
                  <XIcon size={12} stroke={2} />
                </button>
              </li>
            );
          })}
        </motion.ul>
      )}
    </AnimatePresence>
  );
}

/** A quoted excerpt at the top of a user message; long ones fold. */
export function QuoteCard({ text }: { text: string }) {
  const t = useT();
  const body = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const [long, setLong] = useState(false);
  useEffect(() => {
    const el = body.current;
    if (!el?.firstElementChild || open) return;
    // Observed, since the Markdown renderer arrives after the first paint.
    const observer = new ResizeObserver(() => setLong(el.scrollHeight > el.clientHeight + 1));
    observer.observe(el);
    observer.observe(el.firstElementChild);
    return () => observer.disconnect();
  }, [open, text]);
  return (
    <div className="quote-card">
      <div ref={body} className={`quote-card-body ${open ? "open" : ""} ${long && !open ? "folded" : ""}`} data-quote-content="">
        <div>
          <Markdown text={text} />
        </div>
      </div>
      {long && (
        <button type="button" className="quote-more" aria-expanded={open} onClick={() => setOpen(!open)}>
          {open ? t("quote.showLess") : t("quote.showMore")}
        </button>
      )}
    </div>
  );
}
