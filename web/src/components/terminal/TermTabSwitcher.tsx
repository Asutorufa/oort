import { useRef, useState } from "react";
import { BotIcon, ChevronDown, TerminalIcon, XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { Popover } from "../ui";

export interface TermTabItem {
  id: string;
  label: string;
  title: string;
  agent: boolean;
  /** `term-dot` modifier (ok / ssh / warn / off). */
  dot: string;
  /** Exit code of a finished agent command, shown instead of the dot. */
  exitCode: number | null;
}

function TabGlyph({ item }: { item: TermTabItem }) {
  return (
    <>
      <span className="term-tab-icon">{item.agent ? <BotIcon size={13} /> : <TerminalIcon size={13} />}</span>
      <span className="term-tab-label">{item.label}</span>
      {item.exitCode != null ? (
        <span className={`term-exit-pill ${item.exitCode === 0 ? "ok" : "err"}`}>{item.exitCode}</span>
      ) : (
        <span className={`term-dot ${item.dot}`} />
      )}
    </>
  );
}

/**
 * The terminal tabs as one dropdown, shown instead of the tab strip when the drawer is narrow
 * (a container query in terminal.css switches between them).
 */
export function TermTabSwitcher({
  items,
  active,
  popoverPlacement = "top",
  onSelect,
  onClose,
}: {
  items: TermTabItem[];
  active: string | null;
  popoverPlacement?: "top" | "bottom";
  onSelect: (id: string) => void;
  onClose: (id: string) => void;
}) {
  const t = useT();
  const anchor = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const current = items.find((x) => x.id === active) ?? items[0];
  if (!current) return null;

  return (
    <>
      <button
        ref={anchor}
        type="button"
        className="term-tab-select"
        aria-haspopup="menu"
        aria-expanded={open}
        title={current.title}
        onClick={() => setOpen((v) => !v)}
      >
        <TabGlyph item={current} />
        {items.length > 1 && <span className="term-tab-count">{items.length}</span>}
        <ChevronDown size={12} />
      </button>
      <Popover
        anchor={anchor}
        open={open}
        onClose={() => setOpen(false)}
        placement={popoverPlacement}
        align="start"
        className="menu-pop term-tab-menu"
        role="menu"
      >
        <div className="menu-list">
          {items.map((item) => (
            <div key={item.id} className={`term-tab-menu-row ${item.id === current.id ? "active" : ""}`}>
              <button
                type="button"
                role="menuitemradio"
                aria-checked={item.id === current.id}
                className="menu-item"
                title={item.title}
                onClick={() => {
                  setOpen(false);
                  onSelect(item.id);
                }}
              >
                <TabGlyph item={item} />
              </button>
              <button
                type="button"
                className="term-tab-close"
                aria-label={t("term.closeTab", { name: item.label })}
                onClick={() => onClose(item.id)}
              >
                <XIcon size={11} />
              </button>
            </div>
          ))}
        </div>
      </Popover>
    </>
  );
}
