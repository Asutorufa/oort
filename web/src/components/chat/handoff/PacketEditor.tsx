import type { ReactNode } from "react";
import type { PacketMode } from "../../../api/handoff";
import { AlertIcon, Spinner } from "../../../brand/Icons";
import { useI18n } from "../../../i18n";
import { estimateTokens } from "../../../lib/hostBlocks";
import { SegmentedControl } from "../../ui";
import type { usePacket } from "./shared";

/** The text another session will get, editable before it is sent. */
export function PacketEditor<P extends { token_budget: number; fallback_reason?: string }>({ title, packet, pills, rows = 9 }: { title: string; packet: ReturnType<typeof usePacket<P>>; pills?: ReactNode; rows?: number }) {
  const { t, fmt } = useI18n();
  const { preview, loading, error, text } = packet;
  const tokens = estimateTokens(text);
  const over = !!preview && tokens > preview.token_budget;
  return (
    <div className="ho-packet">
      <div className="ho-label-row">
        <span className="ho-label">{title}</span>
        <SegmentedControl<PacketMode>
          size="sm"
          ariaLabel={title}
          value={packet.mode}
          onChange={packet.setMode}
          options={[
            { value: "distilled", label: t("handoff.distilled"), title: t("handoff.distilledHint") },
            { value: "fast", label: t("handoff.fast"), title: t("handoff.fastHint") },
          ]}
        />
        <span className="spacer" />
        {packet.edited && (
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
        <textarea className="mono ho-text" rows={rows} value={text} spellCheck={false} aria-label={title} onChange={(e) => packet.setText(e.target.value)} />
      )}
      {preview?.fallback_reason && (
        <p className="ho-fallback">
          <AlertIcon size={13} />
          {t("handoff.fallback", { reason: preview.fallback_reason })}
        </p>
      )}
    </div>
  );
}
