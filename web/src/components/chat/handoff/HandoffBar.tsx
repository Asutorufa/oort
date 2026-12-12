import { AnimatePresence } from "motion/react";
import { useState } from "react";
import { errorText, handoff, sessions } from "../../../api";
import type { HandoffPeer, HandoffView } from "../../../api/handoff";
import type { SessionDetail } from "../../../api/types";
import { ArrowUpRightIcon, BranchIcon, LockIcon, ShareIcon, UndoIcon } from "../../../brand/Icons";
import { navigate } from "../../../hooks/useHashRoute";
import { useT, type Key } from "../../../i18n";
import { ConfirmModal } from "../../common";
import { useToast } from "../../common/Toast";
import { BACKEND } from "./shared";

const STOP_TRIES = 12;
const STOP_WAIT_MS = 400;

const Pills = ({ from, peer, to }: { from: string; to: string; peer: Pick<HandoffPeer, "worktree_mode"> }) => {
  const t = useT();
  return (
    <span className="ho-bar-pills">
      <span className="plan-pill-s accent mono">
        {from} → {to}
      </span>
      {peer.worktree_mode && <span className="plan-pill-s mono">{t(`handoff.mode.${peer.worktree_mode}` as Key)}</span>}
    </span>
  );
};

/** Where the session stands in handoffs (#200): given a task, waiting for one, or got one back. */
export function HandoffBar({ detail, view, isPhone, onHandOff, onReturn, onChanged }: { detail: SessionDetail; view: HandoffView; isPhone: boolean; onHandOff: () => void; onReturn: () => void; onChanged: () => void }) {
  const t = useT();
  const toast = useToast();
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const { parent } = view;
  const child = view.children[view.children.length - 1];
  const working = detail.status === "running" || detail.status === "needs_approval";

  const reclaim = async () => {
    setConfirm(false);
    setBusy(true);
    try {
      const owner = view.children.find((c) => c.running) ?? (parent?.running ? parent : undefined);
      if (owner) await sessions.cancel(owner.session_id);
      for (let i = 0; ; i++) {
        try {
          await handoff.reclaim(detail.id);
          break;
        } catch (e) {
          // A stopped loop needs a moment to let go.
          if (!owner || i >= STOP_TRIES) throw e;
          await new Promise((r) => setTimeout(r, STOP_WAIT_MS));
        }
      }
      onChanged();
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setBusy(false);
    }
  };

  const owner = child ?? parent;
  return (
    <>
      {view.workspace_locked && owner && (
        <div className="ho-bar locked" role="status">
          <span className="ho-bar-lead" title={`${t("handoff.locked", { child: owner.title })} — ${t("handoff.lockedHint")}`}>
            <LockIcon size={13} />
            <span className="ho-bar-text">
              <b>{t("handoff.locked", { child: owner.title })}</b>
              {!isPhone && <span className="ho-bar-hint">{t("handoff.lockedHint")}</span>}
            </span>
          </span>
          <span className="spacer" />
          <button type="button" className="btn small" onClick={() => navigate("chat", owner.session_id)}>
            <ArrowUpRightIcon size={12} />
            {t("handoff.open")}
          </button>
          <button type="button" className="btn ghost small" disabled={busy} onClick={() => setConfirm(true)}>
            {t("handoff.reclaim")}
          </button>
        </div>
      )}
      {parent && !view.workspace_locked && (
        <div className="ho-bar">
          <span className="ho-bar-lead" title={`${BACKEND[parent.backend]} → ${BACKEND[view.backend]}${view.worktree_mode ? ` · ${t(`handoff.mode.${view.worktree_mode}` as Key)}` : ""}`}>
            <BranchIcon size={13} />
            <span className="ho-bar-text">
              {t("handoff.from")}{" "}
              <button type="button" className="ho-bar-link" onClick={() => navigate("chat", parent.session_id)}>
                {parent.title || t("common.untitled")}
              </button>
            </span>
          </span>
          {!isPhone && <Pills from={BACKEND[parent.backend]} to={BACKEND[view.backend]} peer={view} />}
          {view.status === "returned" && <span className="plan-pill-s ok">{t("handoff.returned")}</span>}
          <span className="spacer" />
          {!isPhone && (
            <button type="button" className="btn small ho-bar-secondary" disabled={working} onClick={onHandOff}>
              <ShareIcon size={12} />
              {t("handoff.next")}
            </button>
          )}
          {view.status === "active" && (
            <button type="button" className="btn primary small" disabled={working} onClick={onReturn}>
              <UndoIcon size={12} />
              {t("handoff.return")}
            </button>
          )}
        </div>
      )}
      {!parent && !view.workspace_locked && child?.status === "returned" && (
        <div className="ho-bar">
          <span className="ho-bar-lead" title={`${BACKEND[child.backend]} → ${BACKEND[view.backend]}${child.worktree_mode ? ` · ${t(`handoff.mode.${child.worktree_mode}` as Key)}` : ""}`}>
            <UndoIcon size={13} />
            <span className="ho-bar-text">
              <button type="button" className="ho-bar-link" onClick={() => navigate("chat", child.session_id)}>
                {t("handoff.returnedFrom", { child: child.title })}
              </button>
            </span>
          </span>
          {!isPhone && <Pills from={BACKEND[child.backend]} to={BACKEND[view.backend]} peer={child} />}
          <span className="spacer" />
          <button type="button" className="btn small" disabled={working} onClick={onHandOff} title={t("handoff.reviewNext")}>
            <ShareIcon size={12} />
            {isPhone ? (
              t("handoff.button")
            ) : (
              <>
                <span className="ho-bar-label-long">{t("handoff.reviewNext")}</span>
                <span className="ho-bar-label-short">{t("handoff.button")}</span>
              </>
            )}
          </button>
        </div>
      )}
      {!parent && !view.workspace_locked && child && child.status !== "returned" && (
        <div className="ho-bar">
          <span className="ho-bar-lead" title={`${BACKEND[view.backend]} → ${BACKEND[child.backend]}${child.worktree_mode ? ` · ${t(`handoff.mode.${child.worktree_mode}` as Key)}` : ""}`}>
            <ShareIcon size={13} />
            <span className="ho-bar-text">
              {t("handoff.to")}{" "}
              <button type="button" className="ho-bar-link" onClick={() => navigate("chat", child.session_id)}>
                {child.title}
              </button>
            </span>
          </span>
          {!isPhone && <Pills from={BACKEND[view.backend]} to={BACKEND[child.backend]} peer={child} />}
        </div>
      )}
      <AnimatePresence>
        {confirm && owner && (
          <ConfirmModal
            title={t("handoff.reclaimTitle")}
            body={t("handoff.reclaimBody", { child: owner.title })}
            confirmLabel={t("handoff.reclaim")}
            cancelLabel={t("common.cancel")}
            icon={<UndoIcon size={18} />}
            onConfirm={() => void reclaim()}
            onClose={() => setConfirm(false)}
          />
        )}
      </AnimatePresence>
    </>
  );
}
