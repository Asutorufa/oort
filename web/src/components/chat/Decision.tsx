import { useState } from "react";
import { useT } from "../../i18n";

/**
 * Footer of every approval: `却下` (quiet) and `承認して実行` (primary), right-aligned. A reason
 * is optional and lives behind "理由を添えて却下", so the default row stays two buttons.
 */
export function DecisionFooter({
  disabled,
  canApprove = true,
  approveLabel,
  plain,
  onApprove,
  onDeny,
}: {
  disabled?: boolean;
  canApprove?: boolean;
  /** Replaces "Approve" (e.g. "Approve on gpu-box"). */
  approveLabel?: string;
  /** Without "Decline with a reason". */
  plain?: boolean;
  onApprove: () => Promise<void>;
  onDeny: (reason: string) => Promise<void>;
}) {
  const [withReason, setWithReason] = useState(false);
  const t = useT();
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const act = async (f: () => Promise<void>) => {
    setBusy(true);
    try {
      await f();
    } catch (e) {
      // Only a failed answer can be given again: after a taken one the card is on its way out.
      setBusy(false);
      throw e;
    }
  };
  // Sent to the agent: fixed text, independent of the UI language.
  const deny = () => act(() => onDeny(reason.trim() || "The user declined."));
  const off = busy || disabled;
  if (withReason) {
    return (
      <div className="decision reason-row">
        <input
          autoFocus
          className="reason"
          placeholder={t("decision.reasonPlaceholder")}
          value={reason}
          onChange={(e) => setReason(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.nativeEvent.isComposing) deny();
            if (e.key === "Escape") setWithReason(false);
          }}
        />
        <button className="btn ghost" disabled={off} onClick={() => setWithReason(false)}>
          {t("common.back")}
        </button>
        <button className="btn" disabled={off} onClick={deny}>
          {t("decision.denyConfirm")}
        </button>
      </div>
    );
  }
  return (
    <div className="decision">
      {!plain && (
        <button className="text-btn" disabled={off} onClick={() => setWithReason(true)}>
          {t("decision.withReason")}
        </button>
      )}
      <span className="spacer" />
      <button className="btn" disabled={off} onClick={deny}>
        {t(plain ? "plug.deny" : "decision.deny")}
      </button>
      <button className="btn primary" disabled={off || !canApprove} onClick={() => act(onApprove)}>
        {approveLabel ?? t("decision.approve")}
      </button>
    </div>
  );
}
