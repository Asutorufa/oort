import { motion } from "motion/react";
import { createContext, useContext, useEffect, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { PlusIcon, Spinner } from "../../brand/Icons";
import { href, replace, type SettingsView } from "../../hooks/useHashRoute";
import { useMediaQuery } from "../../hooks/useQuoteSelection";
import { useViewport } from "../../hooks/useViewport";
import { useT } from "../../i18n";
import { glide } from "../../lib/motion";
import { EntityPicker } from "../ui";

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
 * the page's name; `more` is the row below that bar, and the same place as `main` elsewhere. `list`
 * is the top of the list beside the details, while there is one (`SplitView`).
 */
export const HeaderSlot = createContext<{ main: HTMLElement | null; more: HTMLElement | null; list: HTMLElement | null; setList: (el: HTMLElement | null) => void }>({
  main: null,
  more: null,
  list: null,
  setList: () => {},
});

/**
 * The children add to the list, so they stand on top of it when it is shown. `more`: what concerns
 * the page, and has no room next to its name on a phone.
 */
export function HeaderActions({ more, children }: { more?: ReactNode; children?: ReactNode }) {
  const slot = useContext(HeaderSlot);
  if (slot.list)
    return (
      <>
        {slot.main && more && createPortal(more, slot.main)}
        {createPortal(children, slot.list)}
      </>
    );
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
 * A page of items: the list is a column of its own from the header to the bottom, and the details
 * of the selected one scroll beside it. Without room for both, `list` stands above the details.
 */
export function SplitView({ list, className = "", pageClass = "", children }: { list: ReactNode; className?: string; pageClass?: string; children: ReactNode }) {
  const { setList } = useContext(HeaderSlot);
  const collapsed = useCollapsedList();
  return (
    <div className={`split ${className}`}>
      <aside className="split-list">
        {!collapsed && <div className="split-list-head" ref={setList} />}
        <div className="split-list-body">{list}</div>
      </aside>
      <main data-pane="" className="split-detail">
        <div className={`split-page ${pageClass}`}>{children}</div>
      </main>
    </div>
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

/** No room for a list beside the details (responsive-settings.css collapses the columns there). */
export const useCollapsedList = () => useMediaQuery("(max-width: 900px)");

/** One row of a settings list: icon, name and a line about it; a dot only when it is switched off. */
function ListItem({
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

export interface MasterItem {
  id: string;
  icon: ReactNode;
  iconTitle?: string;
  title: string;
  /** Beside the title, in the list only. */
  badge?: ReactNode;
  /** The word or two about it in the picker, which has no room for `sub`. */
  tag?: string;
  sub: string;
  /** Drawn in the list instead of `sub`. */
  subNode?: ReactNode;
  mono?: boolean;
  off?: string;
  /** Titles the run of items that share it, in the picker. */
  group?: string;
  /** Also found by these words, in the picker. */
  keywords?: string;
}

/** The items of a master-detail page: a list beside the details or, without room for it, one searchable picker. */
export function MasterList({ label, items, icons, selected, onSelect, empty }: { label: string; items: MasterItem[]; /** The icons tell the items apart, so that the picker shows them, too. */ icons?: boolean; selected: string | null; onSelect: (id: string) => void; empty?: string }) {
  const t = useT();
  const collapsed = useCollapsedList();
  if (collapsed)
    return items.length === 0 ? null : (
      <EntityPicker
        label={label}
        value={selected}
        onPick={onSelect}
        placeholder={selected === "new" ? t("picker.newItem") : undefined}
        items={items.map((i) => ({ value: i.id, label: i.title, icon: icons ? i.icon : undefined, tag: i.tag, state: i.off, group: i.group, keywords: [i.sub, i.keywords].filter(Boolean).join(" ") }))}
      />
    );
  return (
    <ul className="md-list">
      {items.map((i) => (
        <ListItem
          key={i.id}
          selected={i.id === selected}
          onSelect={() => onSelect(i.id)}
          icon={i.icon}
          iconTitle={i.iconTitle}
          title={i.badge ? <>{i.title}{i.badge}</> : i.title}
          sub={i.subNode ?? i.sub}
          mono={i.mono}
          off={i.off}
        />
      ))}
      {items.length === 0 && empty && <li className="md-none">{empty}</li>}
    </ul>
  );
}

/** Shown only when there is nothing at all. */
export function EmptyState({ icon, title, children, action, menu }: { icon: ReactNode; title: string; children: ReactNode; action?: { label: string; onClick: () => void }; menu?: ReactNode }) {
  return (
    <div className="md-empty">
      <span className="md-empty-icon">{icon}</span>
      <h2>{title}</h2>
      <p>{children}</p>
      {action && (
        <button type="button" className="head-action" onClick={action.onClick}>
          <PlusIcon size={14} />
          {action.label}
        </button>
      )}
      {menu}
    </div>
  );
}
