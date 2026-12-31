import { AnimatePresence } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { ChevronRightIcon, CompressIcon, StopIcon } from "../../brand/Icons";
import { useNow } from "../../hooks/useNow";
import { useT, useI18n } from "../../i18n";
import type { LiveCompaction } from "../../lib/compaction";
import { duration } from "../../lib/cadence";
import { Modal } from "../common";

const elapsed = (c: LiveCompaction, now: number) =>
  duration(new Date(c.startedAt).toISOString(), new Date(Math.max(c.startedAt, c.endedAt ?? now)).toISOString());

interface Props {
  compaction: LiveCompaction | null;
  /** An external agent summarizes its own context and shows nothing of it. */
  external: boolean;
  onStop: () => Promise<void>;
}

/** The `Summarizing…` divider of the thread, and the dialog behind it. */
export function CompactionStatus({ compaction, external, onStop }: Props) {
  const [open, setOpen] = useState(false);
  return (
    <>
      {compaction && !compaction.outcome && <Banner compaction={compaction} external={external} onOpen={() => setOpen(true)} />}
      {/* The thread contains fixed elements, so the dialog lives outside it. */}
      {createPortal(
        <AnimatePresence>
          {open && compaction && <CompactionModal key="compaction" compaction={compaction} external={external} onStop={onStop} onClose={() => setOpen(false)} />}
        </AnimatePresence>,
        document.body,
      )}
    </>
  );
}

function Banner({ compaction: c, external, onOpen }: { compaction: LiveCompaction; external: boolean; onOpen: () => void }) {
  const t = useT();
  const { fmt } = useI18n();
  const now = useNow();
  return (
    <div className="epoch compacting">
      <button type="button" className="epoch-pill compaction-pill" aria-haspopup="dialog" title={t("compaction.view")} onClick={onOpen}>
        <CompressIcon size={13} />
        <span role="status">{t("ctx.compacting")}</span>
        <span className="compaction-facts compaction-dots">
          {!external && <span>{t(`compaction.${c.phase}`)}</span>}
          <span>{elapsed(c, now)}</span>
          {c.totalChars > 0 && <span>{t("compaction.chars", { n: fmt.compact(c.totalChars) })}</span>}
        </span>
        <ChevronRightIcon size={12} />
      </button>
    </div>
  );
}

function CompactionModal({ compaction: c, external, onStop, onClose }: { compaction: LiveCompaction; external: boolean; onStop: () => Promise<void>; onClose: () => void }) {
  const t = useT();
  const { fmt } = useI18n();
  const running = !c.outcome;
  const now = useTick(running);
  const [stopping, setStopping] = useState(false);
  const [thinkingOpen, setThinkingOpen] = useState<boolean | null>(null);
  const showThinking = thinkingOpen ?? !c.text;
  const stop = async () => {
    setStopping(true);
    await onStop();
    setStopping(false);
  };
  const state = c.outcome ?? (external ? "running" : c.phase === "writing" ? "writingShort" : c.phase);
  const live = running && (external || c.phase !== "waiting");
  const title = (
    <span className="compaction-title">
      {t("compaction.title")}
      <span className={`compaction-badge ${live ? "live" : c.outcome === "done" ? "ok" : ""}`} role="status">
        {t(`compaction.${state}`)}
      </span>
    </span>
  );
  return (
    <Modal title={title} size="lg" onClose={onClose}>
      <div className="compaction-bar compaction-dots">
        <span>{t("compaction.elapsed", { time: elapsed(c, now) })}</span>
        {running && c.lastDeltaAt != null && (
          <span>{t("compaction.lastChunk", { s: fmt.number(Math.max(0, now - c.lastDeltaAt) / 1000, { minimumFractionDigits: 1, maximumFractionDigits: 1 }) })}</span>
        )}
        {!external && <span>{t("compaction.chars", { n: fmt.number(c.totalChars) })}</span>}
      </div>
      {external ? (
        <p className="compaction-note">{t("compaction.external")}</p>
      ) : (
        <>
          {c.truncated && <p className="compaction-note">{t("compaction.truncated")}</p>}
          {c.thinking && (
            <section className="compaction-thinking">
              <button type="button" className="compaction-toggle" aria-expanded={showThinking} onClick={() => setThinkingOpen(!showThinking)}>
                <ChevronRightIcon size={12} />
                <span className="compaction-dots">
                  <span>{t("compaction.thinking")}</span>
                  <span>{t("compaction.chars", { n: fmt.number(c.thinkingChars) })}</span>
                </span>
              </button>
              {showThinking && <Output text={c.thinking} label={t("compaction.thinking")} />}
            </section>
          )}
          {c.text ? (
            <Output text={c.text} label={t("compaction.title")} />
          ) : (
            !c.thinking && <p className="compaction-note">{t(running ? "compaction.noOutputYet" : "compaction.noOutput")}</p>
          )}
        </>
      )}
      {running && (
        <div className="modal-foot compaction-foot">
          <button type="button" className="btn small danger-outline" disabled={stopping} onClick={() => void stop()}>
            <StopIcon size={14} />
            {t("insp.stop")}
          </button>
        </div>
      )}
    </Modal>
  );
}

/** Streamed text that follows its end until the reader scrolls up. */
function Output({ text, label }: { text: string; label: string }) {
  const box = useRef<HTMLPreElement>(null);
  const follow = useRef(true);
  useEffect(() => {
    const el = box.current;
    if (el && follow.current) el.scrollTop = el.scrollHeight;
  }, [text]);
  return (
    <pre
      ref={box}
      className="compaction-output"
      role="region"
      aria-label={label}
      tabIndex={0}
      onScroll={(e) => {
        const el = e.currentTarget;
        follow.current = el.scrollHeight - el.scrollTop - el.clientHeight < 8;
      }}
    >
      {text}
    </pre>
  );
}

/** Finer than `useNow`: the age of the last chunk is shown in tenths of a second. */
function useTick(running: boolean): number {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!running) return;
    const timer = window.setInterval(() => setNow(Date.now()), 200);
    return () => window.clearInterval(timer);
  }, [running]);
  return now;
}
