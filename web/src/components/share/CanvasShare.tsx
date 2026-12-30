import { useRef, useState } from "react";
import { ShareIcon, Spinner } from "../../brand/Icons";
import { useT } from "../../i18n";
import { Popover } from "../ui";
import { MenuRow } from "../ui/MenuRow";
import { useCanvasShare, type CanvasShareTarget } from "./useCanvasShare";

/** The share button of a Library item. */
export function CanvasShare({ disabled, ...target }: CanvasShareTarget & { disabled?: boolean }) {
  const t = useT();
  const anchor = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const { busy, actions } = useCanvasShare(target);

  return (
    <>
      <button ref={anchor} type="button" className={`insp-icon ${open ? "on" : ""}`} disabled={disabled || busy} onClick={() => setOpen((o) => !o)} aria-haspopup="menu" aria-expanded={open} aria-label={t("share.canvas")} title={t("share.canvas")}>
        {busy ? <Spinner size={14} /> : <ShareIcon size={14} />}
      </button>
      <Popover anchor={anchor} open={open} onClose={() => setOpen(false)} placement="bottom" align="end" className="menu-pop" role="menu">
        <div className="menu-list">
          {actions.map((a) => (
            <MenuRow key={a.label} icon={a.icon} onClick={() => (setOpen(false), void a.run())}>
              {a.label}
            </MenuRow>
          ))}
        </div>
      </Popover>
    </>
  );
}
