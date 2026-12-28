import { motion, useReducedMotion } from "motion/react";
import { useEffect, type RefObject } from "react";
import { createPortal } from "react-dom";
import { grow } from "../../../lib/motion";
import { useScopeLook } from "../../../theme/ThemeProvider";

export interface EditorMenuItem {
  id: string;
  label: string;
  /** Shortcut shown at the end. */
  keys?: string;
  disabled?: boolean;
  run: () => void;
}

const MENU_VARIANTS = grow;

/** Right-click menu of the code editor, styled like the file explorer's. */
export function EditorContextMenu({
  menuRef,
  x,
  y,
  groups,
  onClose,
}: {
  menuRef: RefObject<HTMLDivElement | null>;
  x: number;
  y: number;
  /** Separated by lines; empty groups are left out. */
  groups: EditorMenuItem[][];
  onClose: () => void;
}) {
  const reduced = useReducedMotion();
  const look = useScopeLook();

  useEffect(() => {
    menuRef.current?.focus({ preventScroll: true });
  }, [menuRef]);

  const moveFocus = (step: 1 | -1) => {
    const items = [...(menuRef.current?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? [])];
    if (items.length === 0) return;
    const at = items.indexOf(document.activeElement as HTMLButtonElement);
    const next = at < 0 ? (step > 0 ? 0 : items.length - 1) : (at + step + items.length) % items.length;
    items[next].focus();
  };

  return createPortal(
    <motion.div
      ref={menuRef}
      className="wb-ctx-menu wb-editor-menu"
      {...look}
      role="menu"
      tabIndex={-1}
      style={{ top: y, left: x, transformOrigin: "0 0" }}
      variants={reduced ? undefined : MENU_VARIANTS}
      initial={reduced ? false : "hidden"}
      animate={reduced ? undefined : "shown"}
      exit={reduced ? undefined : "exit"}
      onPointerDown={(e) => e.stopPropagation()}
      onContextMenu={(e) => e.preventDefault()}
      onKeyDown={(e) => {
        if (e.key === "ArrowDown" || e.key === "ArrowUp") {
          e.preventDefault();
          moveFocus(e.key === "ArrowDown" ? 1 : -1);
        } else if (e.key === "Escape" || e.key === "Tab") {
          e.preventDefault();
          e.stopPropagation();
          onClose();
        }
      }}
    >
      {groups
        .filter((g) => g.length > 0)
        .map((group, i) => (
          <div key={group[0].id} role="group">
            {i > 0 && <div className="wb-ctx-sep" />}
            {group.map((item) => (
              <button
                key={item.id}
                type="button"
                role="menuitem"
                className="wb-ctx-item"
                disabled={item.disabled}
                onClick={() => {
                  onClose();
                  item.run();
                }}
              >
                <span className="wb-ctx-label">{item.label}</span>
                {item.keys && <span className="wb-ctx-kbd">{item.keys}</span>}
              </button>
            ))}
          </div>
        ))}
    </motion.div>,
    document.body,
  );
}
