import { motion, useDragControls } from "motion/react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { errorText } from "../../api";
import { sideAsk } from "../../api/sideAsk";
import { XIcon } from "../../brand/Icons";
import { useMediaQuery } from "../../hooks/useQuoteSelection";
import { useT } from "../../i18n";
import { grow, sheet as sheetMotion } from "../../lib/motion";
import { fromPress } from "../../lib/press";
import type { Selected } from "../../lib/selectionMarkdown";
import { useScopeLook } from "../../theme/ThemeProvider";
import { copyText } from "../common";
import { Markdown } from "./LazyMarkdown";
import { lightboxOpen } from "./Lightbox";

const WIDTH = 400;

/**
 * An explanation beside the conversation: streamed live, never added to the history. Closing it
 * leaves no trace; the footer can carry the answer over into this chat or a new one.
 */
export function SideAskCard({
  sessionId,
  selected,
  onClose,
  onQuote,
  onContinue,
}: {
  sessionId: string;
  selected: Selected;
  onClose: () => void;
  onQuote?: (answer: string) => void;
  onContinue: (selection: string, answer: string) => Promise<void>;
}) {
  const t = useT();
  const look = useScopeLook();
  const sheet = useMediaQuery("(pointer: coarse), (max-width: 600px)");
  const [answer, setAnswer] = useState("");
  const [state, setState] = useState<"streaming" | "done" | "failed">("streaming");
  const [error, setError] = useState("");
  const [attempt, setAttempt] = useState(0);
  const [copied, setCopied] = useState(false);
  const [continuing, setContinuing] = useState(false);
  const card = useRef<HTMLDivElement>(null);
  const drag = useDragControls();
  // Where the card opens is fixed then; scrolling the thread does not move it.
  const [anchor] = useState(() => {
    const { rect } = selected;
    const left = Math.min(Math.max(rect.left, 12), Math.max(12, window.innerWidth - WIDTH - 12));
    const above = rect.top > window.innerHeight - rect.bottom;
    return above
      ? { left, bottom: Math.max(12, window.innerHeight - rect.top + 8), maxHeight: Math.max(220, Math.min(460, rect.top - 20)) }
      : { left, top: rect.bottom + 8, maxHeight: Math.max(220, Math.min(460, window.innerHeight - rect.bottom - 20)) };
  });
  const question = t("quote.explainPrompt");

  useEffect(() => {
    const abort = new AbortController();
    setAnswer("");
    setError("");
    setState("streaming");
    sideAsk(
      sessionId,
      { selection: selected.text, message_excerpt: selected.excerpt, question },
      (delta) => !abort.signal.aborted && setAnswer((a) => a + delta),
      abort.signal,
    ).then(
      () => !abort.signal.aborted && setState("done"),
      (e) => {
        if (abort.signal.aborted) return;
        setError(errorText(e));
        setState("failed");
      },
    );
    return () => abort.abort();
    // `question` only changes with the UI language, which must not ask again.
    // oxlint-disable-next-line react-hooks/exhaustive-deps
  }, [sessionId, selected, attempt]);

  useEffect(() => {
    const onDown = (e: PointerEvent) => {
      // An image of the answer, shown large, is a layer of its own.
      if (!card.current?.contains(e.target as Node) && !lightboxOpen()) onClose();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || lightboxOpen()) return;
      e.preventDefault();
      e.stopPropagation();
      onClose();
    };
    document.addEventListener("pointerdown", onDown, true);
    window.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("pointerdown", onDown, true);
      window.removeEventListener("keydown", onKey, true);
    };
  }, [onClose]);

  useLayoutEffect(() => {
    // A sheet comes up from the edge.
    if (!sheet) fromPress(card.current);
  }, [sheet]);
  useEffect(() => card.current?.focus(), []);

  const text = answer.trim();
  return createPortal(
    <motion.div
      ref={card}
      className={`side-ask ${sheet ? "sheet" : ""}`}
      {...look}
      style={sheet ? undefined : anchor}
      role="dialog"
      aria-label={t("side.title")}
      tabIndex={-1}
      drag={!sheet}
      dragControls={drag}
      dragListener={false}
      dragMomentum={false}
      variants={sheet ? sheetMotion : grow}
      initial="hidden"
      animate="shown"
      exit="exit"
    >
      <div className="side-ask-head" onPointerDown={(e) => !sheet && drag.start(e)}>
        <strong>{t("side.title")}</strong>
        <span className="muted">{t("side.note")}</span>
        <button type="button" aria-label={t("common.close")} title={t("common.close")} onPointerDown={(e) => e.stopPropagation()} onClick={onClose}>
          <XIcon size={13} stroke={2} />
        </button>
      </div>
      <div className="side-ask-selection">{selected.text}</div>
      <div className="side-ask-body" aria-live="polite" aria-busy={state === "streaming"}>
        {text ? <Markdown text={answer} streaming={state === "streaming"} /> : state === "streaming" && <span className="muted">{t("side.thinking")}</span>}
        {state === "failed" && (
          <div className="side-ask-error" role="alert">
            <span>{t("side.failed", { error })}</span>
            <button type="button" className="btn small" onClick={() => setAttempt(attempt + 1)}>
              {t("side.retry")}
            </button>
          </div>
        )}
      </div>
      <div className="side-ask-foot">
        <button
          type="button"
          className="btn ghost small"
          disabled={!text}
          onClick={async () => {
            await copyText(text);
            setCopied(true);
            window.setTimeout(() => setCopied(false), 1200);
          }}
        >
          {copied ? t("common.copied") : t("common.copy")}
        </button>
        {onQuote && (
          <button type="button" className="btn ghost small" disabled={state !== "done"} onClick={() => onQuote(text)}>
            {t("side.insert")}
          </button>
        )}
        <button
          type="button"
          className="btn ghost small"
          disabled={state !== "done" || continuing}
          onClick={async () => {
            setContinuing(true);
            await onContinue(selected.text, text);
            setContinuing(false);
          }}
        >
          {t("side.continue")}
        </button>
      </div>
    </motion.div>,
    document.body,
  );
}
