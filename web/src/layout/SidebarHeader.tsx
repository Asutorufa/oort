import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { SearchIcon, SidebarIcon, XIcon } from "../brand/Icons";
import { OortMark } from "../brand/OortMark";
import { NotificationsBell } from "../components/notifications/Triggers";
import { href } from "../hooks/useHashRoute";
import { useT } from "../i18n";
import { fade, unfold } from "../lib/motion";
import { COMMAND_PALETTE_SHORTCUT } from "../lib/shortcuts";

/** Where the field unfolds from: roughly the search icon, so its magnifier slides across the row. */
const FOLDED = { left: "60%", opacity: 0, pointerEvents: "none" } as const;
const UNFOLDED = { left: "0%", opacity: 1, pointerEvents: "auto" } as const;

/**
 * The sidebar's top row: brand, search, notifications and collapse. The search icon turns the
 * whole row into the field that filters the list below; it stays open while there is a query.
 */
export function SidebarHeader({
  query,
  onQuery,
  isPhone,
  onCloseMobile,
  onCollapse,
  onOpenPalette,
}: {
  query: string;
  onQuery: (query: string) => void;
  isPhone: boolean;
  onCloseMobile?: () => void;
  onCollapse: () => void;
  onOpenPalette?: () => void;
}) {
  const t = useT();
  const reduced = useReducedMotion();
  const swap = reduced ? { duration: 0 } : fade;
  const [opened, setOpened] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const refocus = useRef(false);
  const searching = opened || query !== "";

  // Only a click on the icon focuses the field: a drawer reopened on a kept query must not raise the keyboard.
  useEffect(() => {
    if (opened) input.current?.focus();
  }, [opened]);

  // Closing from the keyboard or the close button hands focus back to the icon.
  useEffect(() => {
    if (searching || !refocus.current) return;
    refocus.current = false;
    trigger.current?.focus();
  }, [searching]);

  const close = () => {
    refocus.current = true;
    onQuery("");
    setOpened(false);
  };

  // The two states overlap while they swap, so the row keeps its height and the list never moves.
  return (
    <div className="sb-top sb-head">
      <AnimatePresence initial={false}>
        {searching ? (
          <motion.div
            key="search"
            className="sb-search"
            role="search"
            initial={FOLDED}
            animate={UNFOLDED}
            exit={FOLDED}
            transition={reduced ? { duration: 0 } : { left: unfold, opacity: fade }}
            onBlur={(e) => {
              // Still the active element when the whole window loses focus: keep the field then.
              if (e.currentTarget.contains(e.relatedTarget) || e.currentTarget.contains(document.activeElement)) return;
              setOpened(false);
            }}
          >
            <SearchIcon size={14} />
            <input
              ref={input}
              value={query}
              placeholder={t("sidebar.search")}
              aria-label={t("sidebar.search")}
              onFocus={() => setOpened(true)}
              onChange={(e) => onQuery(e.target.value)}
              onKeyDown={(e) => {
                // Escape during IME composition only cancels the composition.
                if (e.key !== "Escape" || e.nativeEvent.isComposing) return;
                e.preventDefault();
                e.stopPropagation();
                close();
              }}
            />
            {!query && onOpenPalette && !isPhone && (
              <button
                type="button"
                className="sb-cmdk-btn"
                // Safari does not focus a clicked button: keep focus here, or the blur removes it before the click.
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => {
                  setOpened(false);
                  onOpenPalette();
                }}
                title={t("cmdk.trigger", { shortcut: COMMAND_PALETTE_SHORTCUT })}
                aria-label={t("cmdk.title")}
              >
                <kbd className="sb-shortcut">{COMMAND_PALETTE_SHORTCUT}</kbd>
              </button>
            )}
            <button
              type="button"
              className="sb-search-clear"
              onMouseDown={(e) => e.preventDefault()}
              onClick={close}
              aria-label={t("common.close")}
              title={t("common.close")}
            >
              <XIcon size={12} />
            </button>
          </motion.div>
        ) : (
          <motion.div
            key="brand"
            className="sb-head-row"
            initial={{ opacity: 0 }}
            animate={{ opacity: 1, pointerEvents: "auto" }}
            exit={{ opacity: 0, pointerEvents: "none" }}
            transition={swap}
          >
            <a className="brand" href={href("chat")} title="Oort" onClick={() => isPhone && onCloseMobile?.()}>
              <OortMark size={20} />
              <span>Oort</span>
            </a>
            <span className="sb-top-actions">
              <button
                ref={trigger}
                type="button"
                className="sb-icon sb-toggle"
                onClick={() => setOpened(true)}
                aria-label={t("sidebar.search")}
                title={t("sidebar.search")}
              >
                <SearchIcon size={16} />
              </button>
              <NotificationsBell onBeforeOpen={isPhone ? onCloseMobile : undefined} />
              <button
                type="button"
                className="sb-icon sb-toggle"
                onClick={() => (isPhone ? onCloseMobile?.() : onCollapse())}
                aria-label={t(isPhone ? "common.close" : "sidebar.collapse")}
                title={t(isPhone ? "common.close" : "sidebar.collapse")}
              >
                {isPhone ? <XIcon size={16} /> : <SidebarIcon size={16} />}
              </button>
            </span>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
