import { AnimatePresence, motion } from "motion/react";
import { createPortal } from "react-dom";
import { useT } from "../../i18n";
import { popover } from "../../lib/motion";
import type { Selected } from "../../lib/selectionMarkdown";
import { useScopeLook } from "../../theme/ThemeProvider";

export interface SelectionHandlers {
  /** Absent when the chat takes no more input. */
  onQuote?: (selected: Selected) => void;
  onExplain?: (selected: Selected) => void;
  onSideAsk: (selected: Selected) => void;
}

function Buttons({ selected, quoteLabel, onQuote, onExplain, onSideAsk }: SelectionHandlers & { selected: Selected; quoteLabel: string }) {
  const t = useT();
  return (
    <>
      {onQuote && (
        <button type="button" className="primary-action" onClick={() => onQuote(selected)}>
          {quoteLabel}
        </button>
      )}
      {onExplain && (
        <button type="button" onClick={() => onExplain(selected)}>
          {t("quote.explain")}
        </button>
      )}
      <button type="button" onClick={() => onSideAsk(selected)} title={t("side.hint")}>
        {t("quote.sideAsk")}
      </button>
    </>
  );
}

/** Keeps the selection (and, on phones, the keyboard) as it is while a button is pressed. */
const keepSelection = {
  "data-selection-ui": "",
  onPointerDown: (e: { preventDefault: () => void }) => e.preventDefault(),
  onMouseDown: (e: { preventDefault: () => void }) => e.preventDefault(),
};

const HEIGHT = 36;
const HALF_WIDTH = 130;

/** The floating pill above a selection (mouse and trackpad). */
export function SelectionPopover({ selected, ...handlers }: SelectionHandlers & { selected: Selected | null }) {
  const t = useT();
  const look = useScopeLook();
  let style = {};
  let below = false;
  if (selected) {
    const { rect } = selected;
    below = rect.top < HEIGHT + 56;
    const middle = Math.min(Math.max(rect.left + rect.width / 2, HALF_WIDTH), window.innerWidth - HALF_WIDTH);
    style = { left: middle, top: below ? rect.bottom + 8 : rect.top - HEIGHT - 8 };
  }
  return createPortal(
    <AnimatePresence>
      {selected && (
        <div className="selection-anchor" style={style}>
          <motion.div className="selection-pop" {...look} role="toolbar" aria-label={t("quote.actions")} variants={popover(below ? "top" : "bottom")} initial="hidden" animate="shown" exit="exit" {...keepSelection}>
            <Buttons selected={selected} quoteLabel={t("quote.quote")} {...handlers} />
          </motion.div>
        </div>
      )}
    </AnimatePresence>,
    document.body,
  );
}

/** Touch screens put their own menu above a selection, so the actions sit above the composer. */
export function SelectionBar({ selected, ...handlers }: SelectionHandlers & { selected: Selected | null }) {
  const t = useT();
  return (
    <AnimatePresence>
      {selected && (
        <motion.div className="selection-bar" role="toolbar" aria-label={t("quote.actions")} variants={popover("bottom")} initial="hidden" animate="shown" exit="exit" {...keepSelection}>
          <Buttons selected={selected} quoteLabel={t("quote.selection")} {...handlers} />
        </motion.div>
      )}
    </AnimatePresence>
  );
}
