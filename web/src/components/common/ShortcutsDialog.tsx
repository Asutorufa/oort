import { motion } from "motion/react";
import { createPortal } from "react-dom";
import { XIcon } from "../../brand/Icons";
import { useT, type Key } from "../../i18n";
import { backdrop, dialog } from "../../lib/motion";
import { fromPress } from "../../lib/press";
import { formatKeycaps, SHORTCUTS, type KeyCombo, type ShortcutCategory, type ShortcutId } from "../../lib/shortcuts";

const CATEGORIES: { id: ShortcutCategory; titleKey: Key }[] = [
  { id: "navigation", titleKey: "shortcuts.category.navigation" },
  { id: "chat", titleKey: "shortcuts.category.chat" },
  { id: "panels", titleKey: "shortcuts.category.panels" },
  { id: "general", titleKey: "shortcuts.category.general" },
];

const LABELS: Record<ShortcutId, Key> = {
  commandPalette: "shortcuts.commandPalette",
  newChat: "shortcuts.newChat",
  shortcutsHelp: "shortcuts.shortcutsHelp",
  stopGeneration: "shortcuts.stopGeneration",
  toggleInspector: "shortcuts.toggleInspector",
  toggleChanges: "shortcuts.toggleChanges",
  toggleTerminal: "shortcuts.toggleTerminal",
  toggleLibraryEdit: "shortcuts.toggleLibraryEdit",
  toggleSettings: "shortcuts.toggleSettings",
  prevSession: "shortcuts.prevSession",
  nextSession: "shortcuts.nextSession",
  closeOverlay: "shortcuts.closeOverlay",
};

export function KeycapGroup({ combo }: { combo: KeyCombo }) {
  const caps = formatKeycaps(combo);
  return (
    <span className="kbd-group">
      {caps.map((cap, idx) => (
        <kbd key={`${cap}-${idx}`} className="kbd-cap">
          {cap}
        </kbd>
      ))}
    </span>
  );
}

/** Keyboard shortcuts cheat sheet modal (`⌘/` or `?` outside inputs). Render inside `AnimatePresence`. */
export function ShortcutsDialog({ onClose }: { onClose: () => void }) {
  const t = useT();
  const all = Object.values(SHORTCUTS);

  return createPortal(
    <motion.div
      className="cmdk-backdrop"
      variants={backdrop}
      initial="hidden"
      animate="shown"
      exit="exit"
      onMouseDown={(e) => e.target === e.currentTarget && onClose()}
    >
      <motion.div
        className="shortcuts-dialog"
        role="dialog"
        aria-modal="true"
        aria-label={t("shortcuts.title")}
        ref={fromPress}
        variants={dialog}
      >
        <div className="shortcuts-head">
          <h2>{t("shortcuts.title")}</h2>
          <button type="button" className="btn ghost small" onClick={onClose} aria-label={t("common.close")}>
            <XIcon size={15} />
          </button>
        </div>

        <div className="shortcuts-body">
          {CATEGORIES.map((cat) => {
            const rows = all.filter((s) => s.category === cat.id);
            if (rows.length === 0) return null;
            return (
              <section key={cat.id} className="shortcuts-section">
                <h3 className="shortcuts-cat">{t(cat.titleKey)}</h3>
                <ul className="shortcuts-list">
                  {rows.map((def) => (
                    <li key={def.id} className="shortcuts-row">
                      <span className="shortcuts-label">{t(LABELS[def.id])}</span>
                      <span className="shortcuts-keys">
                        {def.combos.map((combo, idx) => (
                          <span key={idx} className="shortcuts-combo-wrap">
                            {idx > 0 && <span className="shortcuts-or">{t("shortcuts.or")}</span>}
                            <KeycapGroup combo={combo} />
                          </span>
                        ))}
                      </span>
                    </li>
                  ))}
                </ul>
              </section>
            );
          })}
        </div>
      </motion.div>
    </motion.div>,
    document.body,
  );
}
