import { useRef, useState, type ReactNode } from "react";
import { ChevronDown } from "../../brand/Icons";
import { useT } from "../../i18n";
import { PickList, type PickItem } from "./PickList";
import { Popover } from "./Popover";

/**
 * One of a list that can grow without end (providers, projects, channels…), where there is no room
 * for the list itself: a button with the current item and a popover with all of them, searchable and
 * grouped. Such lists never become a row of pills that scrolls sideways: a mouse can't reach its end.
 */
export function EntityPicker({ label, items, value, onPick, placeholder, action, count = true, compact, align = "stretch", className = "" }: {
  /** What is picked here, for screen readers. */
  label: string;
  items: PickItem[];
  value: string | null | undefined;
  onPick: (value: string) => void;
  /** On the button while no item is picked. */
  placeholder?: string;
  /** A row under the list that does something else than pick. */
  action?: { label: string; icon?: ReactNode; onClick: () => void };
  /** Shows which of how many it is (`4 / 8`). */
  count?: boolean;
  /** A filter in a toolbar: as wide as its text, without the line about the item. */
  compact?: boolean;
  align?: "start" | "end" | "stretch";
  className?: string;
}) {
  const t = useT();
  const trigger = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const at = items.findIndex((i) => i.value === value);
  const current = items[at];
  const close = () => {
    setOpen(false);
    trigger.current?.focus();
  };

  return (
    <>
      <button
        ref={trigger}
        type="button"
        className={`select-trigger entity-pick ${compact ? "compact" : ""} ${open ? "open" : ""} ${className}`}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={`${label}: ${current?.label ?? placeholder ?? t("select.placeholder")}`}
        title={current?.label}
        onClick={() => (open ? close() : setOpen(true))}
        onKeyDown={(e) => {
          if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
          e.preventDefault();
          setOpen(true);
        }}
      >
        {current?.icon && <span className="select-icon">{current.icon}</span>}
        <span className={`select-value ${current ? "" : "placeholder"}`}>{current?.label ?? placeholder ?? t("select.placeholder")}</span>
        {!compact && current?.description && <span className="entity-pick-sub">{current.description}</span>}
        {!compact && current?.tag && <span className="pop-tag">{current.tag}</span>}
        {count && !compact && items.length > 1 && (
          <span className="entity-pick-count">{current ? `${at + 1} / ${items.length}` : items.length}</span>
        )}
        <span className="select-chev">
          <ChevronDown size={compact ? 12 : 14} />
        </span>
      </button>
      <Popover anchor={trigger} open={open} onClose={close} align={align} role="dialog" className="entity-pop">
        <PickList
          label={label}
          placeholder={t("picker.search")}
          items={items}
          value={value ?? undefined}
          onPick={(v) => {
            close();
            if (v !== value) onPick(v);
          }}
        />
        {action && (
          <div className="entity-pop-foot">
            <button
              type="button"
              className="pop-row"
              onClick={() => {
                close();
                action.onClick();
              }}
            >
              {action.icon && <span className="pop-row-icon">{action.icon}</span>}
              <span className="pop-row-text">{action.label}</span>
            </button>
          </div>
        )}
      </Popover>
    </>
  );
}
