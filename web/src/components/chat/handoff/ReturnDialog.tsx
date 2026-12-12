import { useState } from "react";
import { errorText, handoff } from "../../../api";
import type { DeliveryMode, HandoffView, ReturnPreview } from "../../../api/handoff";
import type { SessionDetail } from "../../../api/types";
import { LockIcon, Spinner, UndoIcon } from "../../../brand/Icons";
import { navigate } from "../../../hooks/useHashRoute";
import { useI18n } from "../../../i18n";
import { getDraft, updateDraft } from "../../../lib/drafts";
import { estimateTokens } from "../../../lib/hostBlocks";
import { Modal } from "../../common";
import { Checkbox, SegmentedControl } from "../../ui";
import { PacketEditor } from "./PacketEditor";
import { BACKEND, usePacket } from "./shared";

/** Gives the result and the workspace back to the session the task came from (#200). */
export function ReturnDialog({ detail, view, onClose, onDone }: { detail: SessionDetail; view: HandoffView; onClose: () => void; onDone: () => void }) {
  const { t, fmt } = useI18n();
  const packet = usePacket<ReturnPreview>(
    (mode, refresh) => handoff.returnPreview(detail.id, mode, refresh),
    (p) => p.return_markdown,
    { cacheKey: `return:${detail.id}:${detail.history.total_count}`, canDistill: view.backend === "native" },
  );
  const preview = packet.preview;
  const parent = preview?.parent_title ?? view.parent?.title ?? "";
  const [delivery, setDelivery] = useState<DeliveryMode>("send_now");
  const [stop, setStop] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const deliver = async () => {
    if (!preview || busy) return;
    setBusy(true);
    setError(null);
    try {
      const r = await handoff.deliver(detail.id, { return_text: packet.text, delivery_mode: delivery, stop_child_process: preview.process_alive && stop });
      if (delivery === "prefill_composer") {
        const typed = getDraft(r.parent_session_id).text.trim();
        updateDraft(r.parent_session_id, () => ({ text: `${r.return_text}\n\n${typed}` }));
      }
      onDone();
      onClose();
      navigate("chat", r.parent_session_id);
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
    }
  };

  const diff = preview?.diff_summary;
  const checks = preview?.verification ?? [];
  const passed = checks.filter((c) => c.passed).length;
  const kept = Math.max(0, (detail.context.tokens ?? 0) - estimateTokens(packet.text));
  const compact = (n: number) => fmt.number(n, { notation: "compact", maximumFractionDigits: 1 });
  return (
    <Modal
      size="lg"
      title={
        <span className="ho-title">
          {t("handoff.returnTitle")}
          <span className="plan-pill-s accent mono">
            {BACKEND[view.backend]} → {view.parent ? BACKEND[view.parent.backend] : "…"}
          </span>
        </span>
      }
      subtitle={t("handoff.returnSubtitle", { parent })}
      onClose={onClose}
    >
      <div className="ho-tiles">
        <div>
          <span>{t("handoff.tile.diff")}</span>
          <b className="mono">
            {!diff ? (
              "…"
            ) : diff.branch === null ? (
              t("handoff.tile.noGit")
            ) : (
              <>
                {t("handoff.tile.files", { count: diff.files })} · <i className="good">+{diff.additions}</i> <i className="bad-diff">-{diff.deletions}</i>
              </>
            )}
          </b>
        </div>
        <div title={checks.map((c) => `${c.passed ? "✓" : "✗"} ${c.command}`).join("\n")}>
          <span>{t("handoff.tile.verification")}</span>
          <b className={`mono ${checks.length === 0 ? "" : passed === checks.length ? "good" : "bad-diff"}`}>
            {!preview ? "…" : checks.length > 0 ? t("handoff.tile.passed", { passed, total: checks.length }) : t("handoff.tile.noChecks")}
          </b>
        </div>
        <div title={t("handoff.tile.isolatedHint")}>
          <span>{t("handoff.tile.isolated")}</span>
          <b className="mono">{preview ? t("handoff.tile.isolatedValue", { tokens: compact(kept) }) : "…"}</b>
        </div>
      </div>
      <PacketEditor title={t("handoff.returnPacket")} packet={packet} rows={11} />
      <div className="ho-field">
        <span className="ho-label">{t("handoff.delivery")}</span>
        <SegmentedControl<DeliveryMode>
          full
          ariaLabel={t("handoff.delivery")}
          value={delivery}
          onChange={setDelivery}
          options={[
            { value: "send_now", label: t("handoff.sendNow") },
            { value: "prefill_composer", label: t("handoff.prefill") },
          ]}
        />
        <small className="ho-hint">{t(delivery === "send_now" ? "handoff.sendNowHint" : "handoff.prefillHint")}</small>
      </div>
      {preview?.process_alive && <Checkbox checked={stop} onChange={setStop} label={t("handoff.stopChild")} />}
      {error && (
        <p className="plan-error" role="alert">
          {error}
        </p>
      )}
      <div className="ho-foot">
        {view.worktree_mode !== "fork_worktree" && (
          <span className="ho-safe">
            <LockIcon size={13} />
            {t("handoff.restores")}
          </span>
        )}
        <span className="spacer" />
        <button type="button" className="btn ghost" onClick={onClose}>
          {t("common.cancel")}
        </button>
        <button type="button" className="btn primary" disabled={!preview || !packet.text.trim() || packet.distilling || busy} onClick={() => void deliver()}>
          {busy ? <Spinner size={13} /> : <UndoIcon size={13} />}
          {t("handoff.deliver")}
        </button>
      </div>
    </Modal>
  );
}
