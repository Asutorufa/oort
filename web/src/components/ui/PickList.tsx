import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { Fragment, useEffect, useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { CheckIcon, PlusIcon, SearchIcon, Spinner, XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { fade } from "../../lib/motion";
import { matchItems, stepRow } from "./pickItems";

export interface PickItem {
  value: string;
  label: string;
  /** A second line, for what the name alone does not say. */
  description?: string;
  /** Only where it tells the items apart. */
  icon?: ReactNode;
  /** A word or two at the end of the row (a model, a count). */
  tag?: string;
  /** One word that matters more than `tag` and stands in its place, on the button of an `EntityPicker` as well ("Off"). */
  state?: string;
  /** Titles the run of items that share it. */
  group?: string;
  /** Also found by these words. */
  keywords?: string;
}

/** More than this many items get a search field. */
const SEARCH_FROM = 5;

/** The body of a picker popover: a list that can be searched and walked with the arrow keys. */
export function PickList({ label, placeholder, items, value, onPick, source, heading, loading, custom, note }: {
  label: string;
  /** Of the search field. */
  placeholder: string;
  items: PickItem[];
  value: string | undefined;
  onPick: (value: string) => void;
  /** Where the items come from: another one slides its items in. */
  source?: string;
  heading?: string;
  /** More items are on their way. */
  loading?: boolean;
  /** Any value may be typed in. */
  custom?: boolean;
  note?: string;
}) {
  const t = useT();
  const id = useId();
  const reduced = useReducedMotion() ?? false;
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(-1);
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);

  // Another source has other items.
  useEffect(() => {
    setQuery("");
    setActive(-1);
  }, [source]);
  useEffect(() => {
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
    // On touch the search field would bring up a keyboard over the popover: the row in use, then.
    const field = window.matchMedia("(pointer: coarse)").matches ? null : input.current;
    const row = () => list.current?.querySelector<HTMLElement>('[aria-selected="true"]') ?? list.current?.querySelector("button");
    requestAnimationFrame(() => (field ?? row())?.focus({ preventScroll: true }));
  }, []);
  useEffect(() => {
    list.current?.querySelector(`[data-i="${active}"]`)?.scrollIntoView({ block: "nearest" });
  }, [active]);

  const typed = query.trim();
  const q = typed.toLowerCase();
  const shown = matchItems(items, typed);
  const exact = typed ? (items.find((m) => m.value === typed) ?? items.find((m) => m.value.toLowerCase() === q)) : undefined;
  const searchable = custom || items.length > SEARCH_FROM;

  /** The arrow keys on the items themselves: a short list has no search field to hold the focus. */
  const walk = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const rows = [...e.currentTarget.querySelectorAll("button")];
    const at = rows.indexOf(document.activeElement as HTMLButtonElement);
    e.preventDefault();
    rows[stepRow(at, e.key === "ArrowDown" ? 1 : -1, rows.length)]?.focus();
  };

  return (
    <div className="pick-list">
      {searchable && (
        <div className="pop-search">
          <SearchIcon size={14} />
          <input
            ref={input}
            role="combobox"
            aria-expanded
            aria-controls={id}
            aria-activedescendant={active >= 0 ? `${id}-${active}` : undefined}
            value={query}
            placeholder={placeholder}
            aria-label={placeholder}
            onChange={(e) => {
              setQuery(e.target.value);
              setActive(-1);
            }}
            onKeyDown={(e) => {
              if (e.nativeEvent.isComposing) return;
              if ((e.key === "ArrowDown" || e.key === "ArrowUp") && shown.length) {
                e.preventDefault();
                // The first step goes from the item in use.
                const from = active >= 0 ? active : shown.findIndex((m) => m.value === value);
                setActive(stepRow(from, e.key === "ArrowDown" ? 1 : -1, shown.length));
              } else if (e.key === "Enter") {
                e.preventDefault();
                const hit = shown[active]?.value ?? exact?.value ?? (typed ? (custom ? typed : shown[0]?.value) : undefined);
                if (hit !== undefined) onPick(hit);
              }
            }}
          />
          {query && (
            <button
              type="button"
              className="pop-search-clear"
              aria-label={t("picker.clearFilter")}
              title={t("picker.clearFilter")}
              onClick={() => {
                setQuery("");
                input.current?.focus();
              }}
            >
              <XIcon size={12} />
            </button>
          )}
        </div>
      )}
      <AnimatePresence mode="wait" initial={false}>
        <motion.div
          key={source}
          className="pick-list-body"
          initial={reduced ? false : { opacity: 0, x: 10 }}
          animate={{ opacity: 1, x: 0, transition: fade }}
          exit={reduced ? undefined : { opacity: 0, x: -10, transition: { duration: 0.09 } }}
        >
          {heading && (
            <div className="pop-section-head">
              <span>{heading}</span>
              {items.length > 0 && !loading && <span className="pop-count mono">{shown.length}</span>}
            </div>
          )}
          <div ref={list} id={id} className="pop-list" role="listbox" aria-busy={loading} aria-label={label} onKeyDown={walk}>
            {shown.map((m, i) => {
              const on = m.value === value;
              return (
                <Fragment key={m.value}>
                  {m.group && m.group !== shown[i - 1]?.group && (
                    <div className="pop-section-head" role="presentation">
                      {m.group}
                    </div>
                  )}
                  <button
                    id={`${id}-${i}`}
                    data-i={i}
                    type="button"
                    role="option"
                    aria-selected={on}
                    className={`pop-row ${q ? "" : "arrive"} ${on ? "on" : ""} ${i === active ? "active" : ""}`}
                    onClick={() => onPick(m.value)}
                  >
                    {m.icon && <span className="pop-row-icon">{m.icon}</span>}
                    <span className="pop-row-text">
                      <span className="pop-row-title">
                        <span className={custom ? "mono" : undefined}>{m.label}</span>
                      </span>
                      {m.description && <span className="pop-row-sub">{m.description}</span>}
                    </span>
                    {(m.state ?? m.tag) && <span className="pop-tag">{m.state ?? m.tag}</span>}
                    <span className="pop-check">{on && <CheckIcon size={14} stroke={2} />}</span>
                  </button>
                </Fragment>
              );
            })}
            {custom && typed && !exact && (
              <button type="button" role="option" aria-selected={false} className="pop-row pop-row-custom" onClick={() => onPick(typed)}>
                <PlusIcon size={14} />
                <span className="pop-row-text">
                  <span className="pop-row-title">
                    <span className="mono">{typed}</span>
                  </span>
                  <span className="pop-row-sub">{t("picker.useCustomModel")}</span>
                </span>
                <kbd className="pop-kbd">Enter</kbd>
              </button>
            )}
          </div>
          {!shown.length && typed && !custom && <p className="pick-list-note">{t("picker.noMatch")}</p>}
          {loading && (
            <p className="pick-list-note loading" role="status">
              <Spinner size={13} />
              {t("picker.loadingModels")}
            </p>
          )}
          {note && <p className="pick-list-note">{note}</p>}
        </motion.div>
      </AnimatePresence>
    </div>
  );
}
