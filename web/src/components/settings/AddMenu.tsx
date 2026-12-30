import { Fragment, useEffect, useRef, useState, type KeyboardEvent } from "react";
import { ChevronDown, PlusIcon } from "../../brand/Icons";
import { useViewport } from "../../hooks/useViewport";
import { useT } from "../../i18n";
import { Popover } from "../ui";
import { useCollapsedList } from "./MasterDetail";

export interface AddChoice {
  id: string;
  label: string;
  /** Explains the choice when it is pointed at. */
  hint?: string;
  /** Muted, at the end of the row. */
  tag?: string;
  onPick: () => void;
}

/**
 * The add button of a page whose items come in kinds or from presets: it asks which. `groups` are
 * parted by a line. `plain` is the button inside an empty page, next to the main one.
 */
export function AddMenu({ label, groups, plain }: { label: string; groups: AddChoice[][]; plain?: boolean }) {
  const t = useT();
  const { isPhone } = useViewport();
  const collapsed = useCollapsedList();
  const anchor = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);

  useEffect(() => {
    if (open) list.current?.querySelector("button")?.focus({ preventScroll: true });
  }, [open]);

  const close = () => {
    if (list.current?.contains(document.activeElement)) anchor.current?.focus();
    setOpen(false);
  };

  const onKeyDown = (e: KeyboardEvent) => {
    const rows = [...(list.current?.querySelectorAll("button") ?? [])];
    const at = rows.indexOf(document.activeElement as HTMLButtonElement);
    const to = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: -1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    rows.at(to % rows.length)?.focus();
  };

  return (
    <>
      <button
        ref={anchor}
        type="button"
        className={`head-action ${plain ? "" : "primary-action"}`}
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((o) => !o)}
      >
        <PlusIcon size={14} />
        {isPhone && !plain ? t("common.add") : label}
        <span className="add-menu-caret" aria-hidden="true"><ChevronDown size={12} /></span>
      </button>
      <Popover anchor={anchor} open={open} onClose={close} align={collapsed && !plain ? "end" : "start"} className="menu-pop add-kinds" role="menu">
        <div ref={list} className="menu-list" onKeyDown={onKeyDown}>
          {groups
            .filter((g) => g.length > 0)
            .map((g, i) => (
              <Fragment key={g[0].id}>
                {i > 0 && <div className="wb-ctx-sep" role="separator" />}
                {g.map((c) => (
                  <button
                    key={c.id}
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    title={c.hint}
                    onClick={() => {
                      close();
                      c.onPick();
                    }}
                  >
                    <span className="menu-item-text">
                      <span className="menu-item-label">{c.label}</span>
                    </span>
                    {c.tag && <span className="pop-tag">{c.tag}</span>}
                  </button>
                ))}
              </Fragment>
            ))}
        </div>
      </Popover>
    </>
  );
}
