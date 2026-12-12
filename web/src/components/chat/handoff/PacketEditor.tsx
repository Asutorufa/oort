import type { ReactNode } from "react";
import { AlertIcon, SparkIcon, Spinner } from "../../../brand/Icons";
import { useI18n } from "../../../i18n";
import { estimateTokens } from "../../../lib/hostBlocks";
import type { PacketPreviewBase, Writing } from "./shared";

/** The text another session will get, editable before it is sent. */
export function PacketEditor<P extends PacketPreviewBase>({ title, packet, pills, rows = 9 }: { title: string; packet: Writing<P>; pills?: ReactNode; rows?: number }) {
  const { t, fmt } = useI18n();
  const { preview, loading, distilling, canDistill, error, distillError, fallbackReason, text, source } = packet;
  const tokens = estimateTokens(text);
  const over = !!preview && tokens > preview.token_budget;
  const isDistilled = source === "distilled";
  return (
    <div className="ho-packet">
      <div className="ho-label-row">
        <span className="ho-label">{title}</span>
        {canDistill && (
          <button
            type="button"
            className="btn small ho-ai-btn"
            disabled={loading || distilling || !preview}
            title={t(isDistilled ? "handoff.regenerateHint" : "handoff.summarizeHint")}
            onClick={() => packet.summarize(isDistilled)}
          >
            {distilling ? <Spinner size={12} /> : <SparkIcon size={12} />}
            {t(distilling ? "handoff.summarizing" : isDistilled ? "handoff.regenerate" : "handoff.summarize")}
          </button>
        )}
        {isDistilled && !distilling && (
          <button type="button" className="text-btn" onClick={packet.useFast}>
            {t("handoff.useFast")}
          </button>
        )}
        <span className="spacer" />
        {packet.edited && !distilling && (
          <button type="button" className="text-btn" onClick={packet.reset}>
            {t("handoff.reset")}
          </button>
        )}
        {preview && (
          <span className={`plan-pill-s mono ${over ? "warn" : ""}`} title={over ? t("handoff.overBudget") : undefined}>
            {t("handoff.tokens", { used: fmt.number(tokens), budget: fmt.number(preview.token_budget) })}
          </span>
        )}
        {pills}
      </div>
      {loading ? (
        <div className="ho-writing" role="status">
          <Spinner size={14} />
          {t("handoff.writing")}
        </div>
      ) : error ? (
        <p className="plan-error" role="alert">
          {error}
        </p>
      ) : (
        <textarea className="mono ho-text" rows={rows} value={text} disabled={distilling} spellCheck={false} aria-label={title} onChange={(e) => packet.setText(e.target.value)} />
      )}
      {distillError && (
        <p className="plan-error" role="alert">
          {distillError}
        </p>
      )}
      {fallbackReason && (
        <p className="ho-fallback">
          <AlertIcon size={13} />
          {t("handoff.fallback", { reason: fallbackReason })}
        </p>
      )}
    </div>
  );
}
