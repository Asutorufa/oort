import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useCallback, useEffect, useState } from "react";
import { errorText, sessions } from "../../api";
import type { MissionSessionCard } from "../../api/missionControl";
import type { SessionDetail } from "../../api/types";
import { XIcon } from "../../brand/Icons";
import { SegmentedControl } from "../../components/ui/controls";
import { useT } from "../../i18n";
import { backdrop, fade, unfold } from "../../lib/motion";
import { InspectorActivity } from "./InspectorActivity";
import { InspectorDiff } from "./InspectorDiff";
import { InspectorUsage } from "./InspectorUsage";
import { backendLabel, STATUS_DOT, workspaceLabel, type DrawerTab } from "./MissionCard";

/**
 * Quick Inspector & Takeover: a side drawer over the board that answers, steers, reviews the
 * diff and changes the policy of one session without leaving Mission Control.
 */
export function QuickInspector({
  card,
  tab,
  onTab,
  onClose,
  openChat,
  onError,
}: {
  card: MissionSessionCard;
  tab: DrawerTab;
  onTab: (t: DrawerTab) => void;
  onClose: () => void;
  openChat: (id: string) => void;
  onError: (m: string) => void;
}) {
  const t = useT();
  const [detail, setDetail] = useState<SessionDetail | null>(null);
  const id = card.session_id;
  // The card changes on every coarse event; reload the detail when what it shows can change.
  const stamp = `${card.status}:${card.pending_requests.map((r) => r.request_id).join(",")}:${card.approval_policy}:${card.updated_at}`;

  const load = useCallback(() => {
    sessions
      .getTail(id, 1)
      .then(setDetail)
      .catch((e) => onError(errorText(e)));
  }, [id, onError]);

  useEffect(() => {
    load();
  }, [load, stamp]);

  useEffect(() => {
    setDetail(null);
  }, [id]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const reduced = useReducedMotion();
  const files = card.diff_summary?.files ?? 0;
  const ws = workspaceLabel(card);

  return (
    <>
      <motion.div className="mc-drawer-backdrop" variants={backdrop} initial="hidden" animate="shown" exit="exit" onClick={onClose} />
      <motion.aside
        className="mc-drawer"
        role="dialog"
        aria-modal="true"
        aria-label={t("mc.drawer.label")}
        initial={reduced ? { opacity: 0 } : { x: "100%" }}
        animate={reduced ? { opacity: 1 } : { x: 0 }}
        exit={reduced ? { opacity: 0 } : { x: "100%" }}
        transition={reduced ? { duration: 0 } : unfold}
      >
        <header className="mc-drawer-head">
          <div className="mc-drawer-title">
            <div className="mc-pills">
              <span className={`mc-dot ${STATUS_DOT[card.status]}`} />
              <span className="mc-meta mono">{t(`mc.col.${card.status}`)}</span>
              <span className="mc-pill mono">{backendLabel(t, card)}</span>
              {ws && <span className="mc-pill mono">{ws}</span>}
            </div>
            <h3>{card.title || "—"}</h3>
          </div>
          <div className="mc-drawer-tools">
            <button type="button" className="ghost small" onClick={() => openChat(id)}>
              {t("mc.drawer.openChat")}
            </button>
            <button type="button" className="icon-btn" onClick={onClose} aria-label={t("mc.drawer.close")}>
              <XIcon size={16} />
            </button>
          </div>
        </header>
        <div className="mc-drawer-tabs">
          <SegmentedControl<DrawerTab>
            value={tab}
            onChange={onTab}
            size="sm"
            full
            ariaLabel={t("mc.drawer.label")}
            options={[
              { value: "activity", label: t("mc.tab.activity") },
              { value: "diff", label: files > 0 ? t("mc.tab.diffCount", { count: files }) : t("mc.tab.diff") },
              { value: "usage", label: t("mc.tab.usage") },
            ]}
          />
        </div>
        <div className="mc-drawer-body">
          <AnimatePresence mode="wait" initial={false}>
            <motion.div
              key={tab}
              initial={reduced ? false : { opacity: 0, x: 8 }}
              animate={{ opacity: 1, x: 0 }}
              exit={reduced ? undefined : { opacity: 0, x: -8 }}
              transition={fade}
            >
              {tab === "activity" && <InspectorActivity c={card} detail={detail} onError={onError} openChat={openChat} reload={load} />}
              {tab === "diff" && <InspectorDiff c={card} onError={onError} />}
              {tab === "usage" && <InspectorUsage c={card} detail={detail} onError={onError} reload={load} />}
            </motion.div>
          </AnimatePresence>
        </div>
      </motion.aside>
    </>
  );
}
