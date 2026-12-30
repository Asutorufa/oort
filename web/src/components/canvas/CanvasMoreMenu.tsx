import { useRef, useState } from "react";
import {
  ArrowLeftIcon,
  CheckIcon,
  DownloadIcon,
  FolderIcon,
  LayersIcon,
  MaximizeIcon,
  MinimizeIcon,
  MoreIcon,
  RefreshIcon,
  ShareIcon,
  Spinner,
} from "../../brand/Icons";
import { useT } from "../../i18n";
import { useCanvasShare } from "../share/useCanvasShare";
import { Popover, SlideSwap } from "../ui";
import { MenuRow } from "../ui/MenuRow";
import { useSaveToLibrary, type SaveToLibraryTarget } from "./useSaveToLibrary";

interface Props {
  target: SaveToLibraryTarget;
  /** There is no content yet, or none that can be read. */
  disabled: boolean;
  onDownload: () => void;
  onSaveToWorkspace?: () => void;
  onReloadFile?: () => void;
  maximized: boolean;
  onToggleMaximize?: () => void;
}

/** Everything the header of a canvas has no button for. Keyed by the canvas. */
export function CanvasMoreMenu({ target, disabled, onDownload, onSaveToWorkspace, onReloadFile, maximized, onToggleMaximize }: Props) {
  const t = useT();
  const anchor = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const [sharePage, setSharePage] = useState(false);
  const saving = useSaveToLibrary(target);
  const sharing = useCanvasShare(target);
  const busy = saving.busy || sharing.busy;
  /** Closes the menu and does what was picked. */
  const pick = (act: () => unknown) => () => {
    setOpen(false);
    void act();
  };

  return (
    <>
      <button
        ref={anchor}
        type="button"
        className={`insp-icon ${open ? "on" : ""}`}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-busy={busy}
        aria-label={t("canvas.moreActions")}
        title={t("canvas.moreActions")}
        onClick={() => {
          setSharePage(false);
          setOpen((o) => !o);
        }}
      >
        {busy ? <Spinner size={14} /> : <MoreIcon size={14} />}
      </button>
      <Popover anchor={anchor} open={open} onClose={() => setOpen(false)} placement="bottom" align="end" className="menu-pop lib-slide-pop" role="menu">
        <SlideSwap id={sharePage ? "share" : "main"} at={sharePage ? 1 : 0}>
          {sharePage ? (
            <div className="menu-list lib-menu-page">
              <MenuRow icon={<ArrowLeftIcon size={13} />} className="lib-menu-back" onClick={() => setSharePage(false)}>
                {t("share.canvas")}
              </MenuRow>
              <div className="lib-ctx-divider" />
              {sharing.actions.map((a) => (
                <MenuRow key={a.label} icon={a.icon} onClick={pick(a.run)}>
                  {a.label}
                </MenuRow>
              ))}
            </div>
          ) : (
            <div className="menu-list">
              <MenuRow icon={saving.saved ? <CheckIcon size={14} /> : <LayersIcon size={14} />} disabled={disabled || busy} onClick={pick(saving.save)}>
                {t(saving.saved ? "lib.updateInLibrary" : "lib.saveToLibrary")}
              </MenuRow>
              <MenuRow icon={<ShareIcon size={14} />} more disabled={disabled || busy} onClick={() => setSharePage(true)}>
                {t("share.canvas")}
              </MenuRow>
              <MenuRow icon={<DownloadIcon size={14} />} disabled={disabled} onClick={pick(onDownload)}>
                {t("canvas.download")}
              </MenuRow>
              {onSaveToWorkspace && (
                <MenuRow icon={<FolderIcon size={14} />} disabled={disabled} onClick={pick(onSaveToWorkspace)}>
                  {t("canvas.saveWorkspace")}
                </MenuRow>
              )}
              {(onReloadFile || onToggleMaximize) && <div className="lib-ctx-divider" />}
              {onReloadFile && (
                <MenuRow icon={<RefreshIcon size={14} />} onClick={pick(onReloadFile)}>
                  {t("canvas.reloadFile")}
                </MenuRow>
              )}
              {onToggleMaximize && (
                <MenuRow icon={maximized ? <MinimizeIcon size={14} /> : <MaximizeIcon size={14} />} onClick={pick(onToggleMaximize)}>
                  {t(maximized ? "canvas.restore" : "canvas.maximize")}
                </MenuRow>
              )}
            </div>
          )}
        </SlideSwap>
      </Popover>
    </>
  );
}
