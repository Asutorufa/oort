import { AnimatePresence, LayoutGroup, motion } from "motion/react";
import type { ReactNode } from "react";
import type { MissionSessionCard } from "../../api/missionControl";
import { useT } from "../../i18n";
import { fade } from "../../lib/motion";
import { pendingApprovals } from "../../lib/missionFocus";
import { MissionCard, type CardLayout } from "./MissionCard";
import type { CardActions } from "./shared";

const swap = { initial: { opacity: 0 }, animate: { opacity: 1 }, exit: { opacity: 0 }, transition: fade } as const;

/**
 * Upper zone: what waits for the user and what is running. It adapts to how much there is: a
 * one-line bar for nothing, one full-width card, or a grid.
 */
export function AttentionZone({
  cards,
  projectName,
  actions,
  stacked,
  batch,
}: {
  cards: MissionSessionCard[];
  projectName: (c: MissionSessionCard) => string | undefined;
  actions: CardActions;
  /** One column with compact running rows (tablets and phones). */
  stacked: boolean;
  /** The batch-approve button, where the header has no room for it. */
  batch?: ReactNode;
}) {
  const t = useT();
  const approvals = pendingApprovals(cards).length;
  const questions = cards.reduce((n, c) => n + c.pending_requests.length, 0) - approvals;
  const running = cards.filter((c) => c.status === "running").length;
  const halted = cards.filter((c) => c.status === "halted").length;
  const layout: CardLayout = stacked ? "stack" : cards.length === 1 ? "wide" : "grid";
  const zone = cards.length > 0 && (
    <motion.section key="zone" className="mc-zone" aria-label={t("mc.zone.active")} {...swap}>
      <div className="mc-zone-head">
        <h2>{t("mc.zone.active")}</h2>
        {approvals > 0 && (
          <span className="mc-pill warn mono">
            <span className="mc-dot warn" />
            {t("mc.zone.approvals", { count: approvals })}
          </span>
        )}
        {questions > 0 && <span className="mc-pill warn mono">{t("mc.zone.questions", { count: questions })}</span>}
        {halted > 0 && <span className="mc-pill danger mono">{t("mc.zone.halted", { count: halted })}</span>}
        {running > 0 && (
          <span className="mc-pill accent mono">
            <span className="mc-dot ok" />
            {t("mc.zone.running", { count: running })}
          </span>
        )}
        {batch && <span className="mc-zone-batch">{batch}</span>}
      </div>
      <div className={`mc-cards is-${layout} ${cards.length > 2 ? "many" : ""}`}>
        <LayoutGroup id="mc-board">
          <AnimatePresence mode="popLayout" initial={false}>
            {cards.map((c) => (
              <MissionCard key={c.session_id} c={c} projectName={projectName(c)} actions={actions} layout={layout} />
            ))}
          </AnimatePresence>
        </LayoutGroup>
      </div>
    </motion.section>
  );
  // The one leaves the layout at once, so the list below glides up or down only once.
  return (
    <AnimatePresence mode="popLayout" initial={false}>
      {zone || (
        <motion.section key="quiet" className="mc-quiet" aria-label={t("mc.zone.active")} {...swap}>
          <span className="mc-dot lg ok" />
          <strong>{t("mc.zone.active")}</strong>
          <span className="mc-ellipsis">{t("mc.zone.quiet")}</span>
        </motion.section>
      )}
    </AnimatePresence>
  );
}
