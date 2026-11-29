import { motion } from "motion/react";
import { createContext, useContext, useEffect, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { ArrowLeftIcon, PlusIcon } from "../../brand/Icons";
import { href, replace, type SettingsView } from "../../hooks/useHashRoute";
import { useT } from "../../i18n";
import { spring } from "../../lib/motion";

const NARROW_QUERY = "(max-width: 900px)";

/** Tracks whether the viewport is in narrow single-column master-detail mode (`<= 900px`). */
export function useIsNarrow(): boolean {
  const [narrow, setNarrow] = useState(() =>
    typeof window !== "undefined" ? window.matchMedia(NARROW_QUERY).matches : false,
  );
  useEffect(() => {
    const mql = window.matchMedia(NARROW_QUERY);
    const onChange = () => setNarrow(mql.matches);
    onChange();
    mql.addEventListener("change", onChange);
    return () => mql.removeEventListener("change", onChange);
  }, []);
  return narrow;
}

/** The right side of the settings page header, where a page puts its primary action. */
export const HeaderSlot = createContext<HTMLElement | null>(null);

export function HeaderActions({ children }: { children: ReactNode }) {
  const slot = useContext(HeaderSlot);
  return slot ? createPortal(children, slot) : null;
}

export function AddButton({ label, onClick }: { label: string; onClick: () => void }) {
  return (
    <button type="button" className="head-action primary-action" onClick={onClick}>
      <PlusIcon size={14} />
      {label}
    </button>
  );
}

/** Narrow-screen button to return from a detail editor to the full-height list. */
export function BackToList({ onBack }: { onBack: () => void }) {
  const t = useT();
  return (
    <button type="button" className="md-back" onClick={onBack}>
      <ArrowLeftIcon size={14} />
      {t("settings.backToList")}
    </button>
  );
}

/**
 * On wide screens, keeps an item open whenever there is one: with nothing (or something deleted)
 * selected, goes to `preferred`, else the first item. On narrow screens (`<= 900px`), stays on the
 * list when nothing is selected and returns to the list if the selected item was deleted.
 * Replaces the history entry, so Back is not trapped.
 */
export function useAutoSelect<T extends { id: string }>(view: SettingsView, items: T[] | null, selected: string | null, preferred?: (x: T) => boolean) {
  const narrow = useIsNarrow();
  useEffect(() => {
    if (!items?.length || selected === "new" || items.some((x) => x.id === selected)) return;
    // Settings may be closing, or the route may already have moved on: never pull it back.
    if (window.location.hash !== href(view, selected)) return;
    if (narrow) {
      if (selected != null) replace(view);
      return;
    }
    replace(view, (items.find((x) => preferred?.(x)) ?? items[0]).id);
  }, [view, items, selected, narrow]); // eslint-disable-line react-hooks/exhaustive-deps
}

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
        {selected && <motion.span layoutId="md-item-active" className="nav-highlight" transition={spring} />}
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
