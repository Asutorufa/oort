import { AnimatePresence, motion } from "motion/react";
import { ArrowDownIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { popover } from "../../lib/motion";

/** Floats above the composer while the thread is scrolled up; the dot says output is arriving. */
export function ScrollToBottom({ show, live, onClick }: { show: boolean; live: boolean; onClick: () => void }) {
  const t = useT();
  const label = live ? t("thread.scrollBottomLive") : t("thread.scrollBottom");
  return (
    <div className="scroll-bottom-anchor">
      <AnimatePresence>
        {show && (
          <motion.button type="button" className="scroll-bottom" aria-label={label} title={label} onClick={onClick} variants={popover("bottom")} initial="hidden" animate="shown" exit="exit">
            <ArrowDownIcon size={16} />
            {live && <span className="scroll-bottom-dot" />}
          </motion.button>
        )}
      </AnimatePresence>
    </div>
  );
}
