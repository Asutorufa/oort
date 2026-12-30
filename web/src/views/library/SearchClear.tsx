import { AnimatePresence, motion } from "motion/react";
import { XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { snappy } from "../../lib/motion";

const away = { opacity: 0, scale: 0.5 };

/** Empties a search field; there while something is in it. */
export function SearchClear({ shown, onClear }: { shown: boolean; onClear: () => void }) {
  const t = useT();
  return (
    <AnimatePresence initial={false}>
      {shown && (
        <motion.button
          key="clear"
          type="button"
          className="lib-search-clear"
          aria-label={t("common.close")}
          initial={away}
          animate={{ opacity: 1, scale: 1 }}
          exit={away}
          transition={snappy}
          onClick={onClear}
        >
          <XIcon size={12} />
        </motion.button>
      )}
    </AnimatePresence>
  );
}
