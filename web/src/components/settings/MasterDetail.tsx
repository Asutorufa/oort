import { motion } from "motion/react";
import { createContext, useContext, useEffect, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { PlusIcon, Spinner } from "../../brand/Icons";
import { href, replace, type SettingsView } from "../../hooks/useHashRoute";
import { useViewport } from "../../hooks/useViewport";
import { useT } from "../../i18n";
import { glide } from "../../lib/motion";

/** Centered loading spinner for settings pages and list panes. */
export function SettingsLoading({ compact }: { compact?: boolean }) {
  const t = useT();
  return (
    <div className={`settings-loading ${compact ? "compact" : ""}`} role="status" aria-label={t("common.loading")}>
      <Spinner size={compact ? 16 : 18} />
    </div>
  );
}

/**
 * Where a page puts its buttons: `main` is the right side of the header, on phones of the bar with
 * the page's name; `more` is the row below that bar, and the same place as `main` elsewhere.
 */
export const HeaderSlot = createContext<{ main: HTMLElement | null; more: HTMLElement | null }>({ main: null, more: null });

/** `more`: what there is no room for next to the page's name on a phone (anything but the primary action). */
export function HeaderActions({ more, children }: { more?: ReactNode; children?: ReactNode }) {
  const slot = useContext(HeaderSlot);
  if (slot.more === slot.main) return slot.main && createPortal(<>{more}{children}</>, slot.main);
  return (
    <>
      {slot.more && more && createPortal(more, slot.more)}
      {slot.main && createPortal(children, slot.main)}
    </>
  );
}

export function AddButton({ label, onClick }: { label: string; onClick: () => void }) {
  const t = useT();
  const { isPhone } = useViewport();
  return (
    <button type="button" className="head-action primary-action" aria-label={label} onClick={onClick}>
      <PlusIcon size={14} />
      {isPhone ? t("common.add") : label}
    </button>
  );
}

/**
 * Keeps an item open whenever there is one: with nothing (or something deleted) selected, goes to
 * `preferred`, else the first item. Replaces the history entry, so Back is not trapped.
 */
export function useAutoSelect<T extends { id: string }>(view: SettingsView, items: T[] | null, selected: string | null, preferred?: (x: T) => boolean) {
  useEffect(() => {
    if (!items?.length || selected === "new" || items.some((x) => x.id === selected)) return;
    // Settings may be closing, or the route may already have moved on: never pull it back.
    if (window.location.hash !== href(view, selected)) return;
    replace(view, (items.find((x) => preferred?.(x)) ?? items[0]).id);
  }, [view, items, selected]); // eslint-disable-line react-hooks/exhaustive-deps
}

/**
 * The highlight behind the selected entry of a list or a row of pills; it travels to the next one as
 * the details (marked `data-pane`) slide the same way (SettingsWorkspace). `id` tells apart two lists
 * on one page.
 */
export const ItemHighlight = ({ id = "item-active" }: { id?: string }) => <motion.span layoutId={id} className="nav-highlight item-highlight" transition={glide} aria-hidden="true" />;

/** One row of a settings list: icon, name and a line about it; a dot only when it is switched off. */
export function ListItem({
  selected,
  onSelect,
  icon,
  iconTitle,
  title,
  sub,
  mono,
  off,
}: {
  selected: boolean;
  onSelect: () => void;
  icon: ReactNode;
  iconTitle?: string;
  title: ReactNode;
  sub: ReactNode;
  /** `sub` is a model id, command or URL. */
  mono?: boolean;
  /** Set (to the word for it) when the item is disabled. */
  off?: string;
}) {
  return (
    <li>
      <button type="button" className={`md-item ${selected ? "selected" : ""}`} aria-current={selected || undefined} onClick={onSelect}>
        {selected && <ItemHighlight />}
        <span className="md-icon" title={iconTitle}>
          {icon}
        </span>
        <span className="md-text">
          <span className="md-title">{title}</span>
          <span className={`md-sub ${mono ? "mono" : ""}`} title={typeof sub === "string" ? sub : undefined}>
            {sub}
          </span>
        </span>
        {off && <span className="md-off" role="img" aria-label={off} title={off} />}
      </button>
    </li>
  );
}

/** Shown only when there is nothing at all. */
export function EmptyState({ icon, title, children, action }: { icon: ReactNode; title: string; children: ReactNode; action: { label: string; onClick: () => void } }) {
  return (
    <div className="md-empty">
      <span className="md-empty-icon">{icon}</span>
      <h2>{title}</h2>
      <p>{children}</p>
      <button type="button" className="head-action" onClick={action.onClick}>
        <PlusIcon size={14} />
        {action.label}
      </button>
    </div>
  );
}
