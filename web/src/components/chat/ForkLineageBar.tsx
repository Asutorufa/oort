import { useState } from "react";
import type { SessionBranchesResponse } from "../../api/types";
import { BranchIcon, ChevronRightIcon, PlusIcon, Spinner } from "../../brand/Icons";
import { useT } from "../../i18n";

export interface ForkLineageBarProps {
  sessionId: string;
  branchCount: number;
  branchesResp: SessionBranchesResponse | null;
  canFork: boolean;
  isPhone: boolean;
  onSwitchBranch: (targetSessionId: string, forkPointSeq: number) => Promise<void>;
  onForkCurrent: () => Promise<void>;
}

/**
 * Compact `thread/fork` lineage strip (#176): shows `main` / forked branches and a quick
 * `Fork from current turn` action on desktop, and a compact branch summary pill on mobile.
 */
export function ForkLineageBar({
  sessionId,
  branchCount,
  branchesResp,
  canFork,
  isPhone,
  onSwitchBranch,
  onForkCurrent,
}: ForkLineageBarProps) {
  const t = useT();
  const [busy, setBusy] = useState(false);

  const latestPoint = branchesResp?.branch_points?.[branchesResp.branch_points.length - 1] ?? null;
  const branches = latestPoint?.branches ?? [];
  const total = Math.max(branchCount, branches.length);

  if (total <= 1) return null;

  const activeIdx = Math.max(
    0,
    branches.findIndex((b) => b.session_id === sessionId),
  );
  const activeName = activeIdx === 0 ? t("fork.main") : t("fork.branchLabel", { index: activeIdx + 1 });

  const handleFork = async () => {
    if (busy || !canFork) return;
    setBusy(true);
    try {
      await onForkCurrent();
    } finally {
      setBusy(false);
    }
  };

  if (isPhone) {
    return (
      <div className="fork-lineage-mobile" role="navigation" aria-label={t("fork.lineageAria")}>
        <span className="fork-lineage-pill active">
          <BranchIcon size={11} />
          <span className="mono">{t("fork.mobileSummary", { active: activeName, count: total })}</span>
        </span>
        {canFork && (
          <button type="button" className="fork-lineage-action" disabled={busy} onClick={() => void handleFork()}>
            {busy ? <Spinner size={11} /> : <PlusIcon size={11} />}
            <span>{t("fork.btn")}</span>
          </button>
        )}
      </div>
    );
  }

  return (
    <div className="fork-lineage-bar" role="navigation" aria-label={t("fork.lineageAria")}>
      <span className="fork-lineage-lead">
        <BranchIcon size={12} />
      </span>
      <div className="fork-lineage-track">
        {branches.length > 0 ? (
          branches.map((b, idx) => {
            const isCurrent = b.session_id === sessionId;
            const label = idx === 0 ? t("fork.main") : t("fork.branchLabel", { index: idx + 1 });
            return (
              <span key={b.session_id} className="fork-lineage-node">
                {idx > 0 && <span className="fork-lineage-arrow" aria-hidden="true"><ChevronRightIcon size={11} /></span>}
                <button
                  type="button"
                  className={`fork-lineage-pill ${isCurrent ? "active" : ""}`}
                  aria-current={isCurrent ? "page" : undefined}
                  title={b.model ? `${label} · ${b.model}` : label}
                  onClick={() => {
                    if (!isCurrent && latestPoint) {
                      void onSwitchBranch(b.session_id, latestPoint.fork_point_seq);
                    }
                  }}
                >
                  <span className="mono">{label}</span>
                </button>
              </span>
            );
          })
        ) : (
          <span className="fork-lineage-pill active">
            <span className="mono">{t("fork.btnCount", { count: total })}</span>
          </span>
        )}
      </div>
      {canFork && (
        <button type="button" className="fork-lineage-action" disabled={busy} onClick={() => void handleFork()}>
          {busy ? <Spinner size={11} /> : <PlusIcon size={11} />}
          <span>{t("fork.fromCurrent")}</span>
        </button>
      )}
    </div>
  );
}
