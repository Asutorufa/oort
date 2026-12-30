import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { errorText, library } from "../../api";
import { CheckIcon, CopyIcon, InfoIcon, LayersIcon, QuoteIcon, Spinner, StopIcon, VolumeIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { toggleSpeakMessage, useTtsStatus } from "../../lib/ttsPlayer";
import { useToast } from "../common/Toast";

const COPIED_MS = 1500;

export function CopyButton({ text, iconOnly }: { text: string; iconOnly?: boolean }) {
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
  if (iconOnly)
    return (
      <button type="button" className="msg-icon-btn" onClick={() => void copy()} aria-label={copied ? t("msg.copied") : t("msg.copy")} title={t("msg.copyHint")}>
        {copied ? <CheckIcon size={16} stroke={2.2} /> : <CopyIcon size={16} />}
      </button>
    );
  return (
    <button type="button" className="msg-action-btn" onClick={() => void copy()} title={t("msg.copyHint")}>
      {copied ? <CheckIcon size={12} stroke={2.2} /> : <CopyIcon size={12} />}
      <span aria-live="polite">{copied ? t("msg.copied") : t("msg.copy")}</span>
    </button>
  );
}

function SpeakButton({ text, iconOnly }: { text: string; iconOnly?: boolean }) {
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

  if (iconOnly)
    return (
      <button
        type="button"
        className={`msg-icon-btn ${active ? "on" : ""}`}
        aria-pressed={active}
        onClick={onClick}
        aria-label={active ? t("msg.speakStop") : t("msg.speak")}
        title={active ? t("msg.speakStop") : t("msg.speakHint")}
      >
        {status === "loading" ? <Spinner size={14} /> : status === "playing" ? <StopIcon size={14} /> : <VolumeIcon size={16} />}
      </button>
    );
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

function SaveNoteButton({ text, iconOnly }: { text: string; iconOnly?: boolean }) {
  const t = useT();
  const toast = useToast();
  const [saved, setSaved] = useState(false);
  const [busy, setBusy] = useState(false);

  const onSave = async () => {
    if (busy || !text.trim()) return;
    setBusy(true);
    try {
      const firstLine =
        text
          .split("\n")
          .map((l) => l.replace(/^#+\s*/, "").trim())
          .find((l) => l.length > 0) ?? t("lib.titlePlaceholder");
      const title = firstLine.length > 72 ? `${firstLine.slice(0, 72)}…` : firstLine;
      const created = await library.createItem({
        title,
        kind: "markdown",
        content: text,
      });
      setSaved(true);
      toast(t("lib.savedToast", { title: created.title }));
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setBusy(false);
    }
  };

  if (iconOnly)
    return (
      <button
        type="button"
        className={`msg-icon-btn ${saved ? "on" : ""}`}
        disabled={busy}
        onClick={() => void onSave()}
        aria-label={t("lib.saveAsNote")}
        title={t("lib.saveAsNote")}
      >
        {busy ? <Spinner size={14} /> : saved ? <CheckIcon size={15} stroke={2.2} /> : <LayersIcon size={15} />}
      </button>
    );
  return (
    <button type="button" className="msg-action-btn" disabled={busy} onClick={() => void onSave()} title={t("lib.saveAsNote")}>
      {busy ? <Spinner size={12} /> : saved ? <CheckIcon size={12} stroke={2.2} /> : <LayersIcon size={12} />}
      <span>{t("lib.saveAsNote")}</span>
    </button>
  );
}

/** An icon-only action (28px square) for the assistant turn's action row. */
export function IconAction({ label, hint, onClick, children }: { label: string; hint?: string; onClick: () => void; children: ReactNode }) {
  return (
    <button type="button" className="msg-icon-btn" onClick={onClick} aria-label={label} title={hint ?? label}>
      {children}
    </button>
  );
}

/**
 * Copy, read aloud, quote and inspect for one message or assistant turn; each is shown when it
 * applies. `iconOnly` gives the assistant turn's quiet icon row (Stitch action row).
 */
export function MessageActions({ text, onQuote, onInspect, iconOnly }: { text: string; onQuote?: (text: string) => void; onInspect?: () => void; iconOnly?: boolean }) {
  const t = useT();
  if (iconOnly)
    return (
      <>
        {text && <CopyButton text={text} iconOnly />}
        {text && <SaveNoteButton text={text} iconOnly />}
        {text && <SpeakButton text={text} iconOnly />}
        {text && onQuote && (
          <IconAction label={t("msg.quote")} hint={t("msg.quoteHint")} onClick={() => onQuote(text)}>
            <QuoteIcon size={16} />
          </IconAction>
        )}
        {onInspect && (
          <IconAction label={t("msg.inspect")} hint={t("msg.inspectHint")} onClick={onInspect}>
            <InfoIcon size={16} />
          </IconAction>
        )}
      </>
    );
  return (
    <>
      {text && <CopyButton text={text} />}
      {text && <SaveNoteButton text={text} />}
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
