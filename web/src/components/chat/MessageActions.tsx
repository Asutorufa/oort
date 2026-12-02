import { useEffect, useId, useRef, useState } from "react";
import { CheckIcon, CopyIcon, InfoIcon, QuoteIcon, Spinner, StopIcon, VolumeIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { toggleSpeakMessage, useTtsStatus } from "../../lib/ttsPlayer";
import { useToast } from "../common/Toast";

const COPIED_MS = 1500;

function CopyButton({ text }: { text: string }) {
  const t = useT();
  const toast = useToast();
  const [copied, setCopied] = useState(false);
  const timer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  const copy = async () => {
    try {
      // Absent outside secure contexts (plain HTTP on another host), which lands in `catch` too.
      await navigator.clipboard.writeText(text);
      setCopied(true);
      window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => setCopied(false), COPIED_MS);
    } catch {
      toast(t("msg.copyFailed"), "error");
    }
  };
  return (
    <button type="button" className="msg-action-btn" onClick={() => void copy()} title={t("msg.copyHint")}>
      {copied ? <CheckIcon size={12} stroke={2.2} /> : <CopyIcon size={12} />}
      <span aria-live="polite">{copied ? t("msg.copied") : t("msg.copy")}</span>
    </button>
  );
}

function SpeakButton({ text }: { text: string }) {
  const id = useId();
  const t = useT();
  const toast = useToast();
  const status = useTtsStatus(id);
  const active = status !== "idle";

  const onClick = () => {
    void toggleSpeakMessage(id, text, (err) => {
      toast(err === "UNSUPPORTED" ? t("tts.unsupported") : t("tts.failed", { error: err }), "error");
    });
  };

  return (
    <button
      type="button"
      className={`msg-action-btn ${active ? "on" : ""}`}
      aria-pressed={active}
      onClick={onClick}
      title={active ? t("msg.speakStop") : t("msg.speakHint")}
    >
      {status === "loading" ? <Spinner size={12} /> : status === "playing" ? <StopIcon size={11} /> : <VolumeIcon size={12} />}
      <span>{active ? t("msg.speakStop") : t("msg.speak")}</span>
    </button>
  );
}

/** Copy, read aloud, quote and inspect for one message or assistant turn; each is shown when it applies. */
export function MessageActions({ text, onQuote, onInspect }: { text: string; onQuote?: (text: string) => void; onInspect?: () => void }) {
  const t = useT();
  return (
    <>
      {text && <CopyButton text={text} />}
      {text && <SpeakButton text={text} />}
      {text && onQuote && (
        <button type="button" className="msg-action-btn" onClick={() => onQuote(text)} title={t("msg.quoteHint")}>
          <QuoteIcon size={12} />
          <span>{t("msg.quote")}</span>
        </button>
      )}
      {onInspect && (
        <button type="button" className="msg-action-btn" onClick={onInspect} title={t("msg.inspectHint")}>
          <InfoIcon size={12} />
          <span>{t("msg.inspect")}</span>
        </button>
      )}
    </>
  );
}
