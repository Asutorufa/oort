import { motion } from "motion/react";
import { useCallback, useEffect, useState } from "react";
import { errorText, sessions } from "../../api";
import type { MissionSessionCard } from "../../api/missionControl";
import type { SessionDetail } from "../../api/types";
import { XIcon } from "../../brand/Icons";
import { SegmentedControl } from "../../components/ui/controls";
import { useT } from "../../i18n";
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

  const files = card.diff_summary?.files ?? 0;
  const ws = workspaceLabel(card);

  return (
    <>
      <motion.div className="mc-drawer-backdrop" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} onClick={onClose} />
      <motion.aside
        className="mc-drawer"
        role="dialog"
        aria-modal="true"
        aria-label={t("mc.drawer.label")}
        initial={{ x: "100%" }}
        animate={{ x: 0 }}
        exit={{ x: "100%" }}
        transition={{ type: "spring", stiffness: 420, damping: 40 }}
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
          {tab === "activity" && <InspectorActivity c={card} detail={detail} onError={onError} openChat={openChat} reload={load} />}
          {tab === "diff" && <InspectorDiff c={card} onError={onError} />}
          {tab === "usage" && <InspectorUsage c={card} detail={detail} onError={onError} reload={load} />}
        </div>
      </motion.aside>
    </>
  );
}
