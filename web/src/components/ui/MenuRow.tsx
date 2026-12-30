import type { ReactNode } from "react";
import { ChevronRightIcon } from "../../brand/Icons";

/** A row of a menu of actions; `more` leads to another page of the menu. */
export function MenuRow({ icon, more, className = "", disabled, onClick, children }: { icon: ReactNode; more?: boolean; className?: string; disabled?: boolean; onClick: () => void; children: ReactNode }) {
  return (
    <button type="button" role="menuitem" className={`menu-item ${className}`} disabled={disabled} onClick={onClick}>
      <span className="menu-item-icon">{icon}</span>
      <span className="menu-item-label">{children}</span>
      {more && <ChevronRightIcon size={13} />}
    </button>
  );
}
