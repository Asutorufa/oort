import { useRef, useState } from "react";
import { SwapIcon } from "../brand/AppIcons";
import { ArchiveIcon, ArrowLeftIcon, ChevronRightIcon, SettingsIcon } from "../brand/Icons";
import { Popover } from "../components/ui";
import { useT } from "../i18n";
import { setUiMode, useUiMode } from "../lib/uiMode";

/**
 * The expanded sidebar's one-row footer: the local agent's status (opening a menu with the mode
 * switch, the archive and the version), then Archive and Settings as icons. Kept to one row so
 * the conversation list gets the height.
 */
export function SidebarFooter({
  connected,
  version,
  inArchive,
  archivedCount,
  onToggleArchive,
  onOpenSettings,
  settingsHint,
}: {
  connected: boolean;
  version: string;
  inArchive: boolean;
  archivedCount: number;
  onToggleArchive: () => void;
  onOpenSettings: () => void;
  settingsHint: string;
}) {
  const t = useT();
  const anchor = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  // The saved mode, not `useSimplified`: Everyday + Advanced is still Everyday.
  const everyday = useUiMode().mode === "everyday";
  const archiveLabel = inArchive ? t("sidebar.backToChats") : t("sidebar.archived", { count: archivedCount });
  const pick = (run: () => void) => () => {
    setOpen(false);
    run();
  };
  return (
    <div className="sb-bottom sb-foot">
      <button
        ref={anchor}
        type="button"
        className={`sb-foot-status ${open ? "active" : ""}`}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        <span className={`sb-status-dot ${connected ? "ok" : "warn"}`} aria-hidden="true" />
        <span className="sb-foot-label">{connected ? t("sidebar.localAgentReady") : t("sidebar.localAgentOffline")}</span>
        <span className="sb-foot-chev" aria-hidden="true">
          <ChevronRightIcon size={12} />
        </span>
      </button>
      <button type="button" className={`sb-icon sb-foot-btn ${inArchive ? "active" : ""}`} aria-pressed={inArchive} title={archiveLabel} aria-label={archiveLabel} onClick={onToggleArchive}>
        {inArchive ? <ArrowLeftIcon size={16} /> : <ArchiveIcon size={16} />}
      </button>
      <button type="button" className="sb-icon sb-foot-btn" title={settingsHint} aria-label={t("settings.title")} onClick={onOpenSettings}>
        <SettingsIcon size={16} />
      </button>
      <Popover anchor={anchor} open={open} onClose={() => setOpen(false)} placement="top" className="menu-pop sb-foot-menu" role="menu">
        <div className="menu-list">
          <button type="button" role="menuitem" className="menu-item" onClick={pick(() => setUiMode(everyday ? "workbench" : "everyday"))}>
            <span className="menu-item-icon">
              <SwapIcon size={15} />
            </span>
            {t(everyday ? "everyday.switchToWorkbench" : "everyday.switchToEveryday")}
          </button>
          <button type="button" role="menuitem" className="menu-item" onClick={pick(onToggleArchive)}>
            <span className="menu-item-icon">{inArchive ? <ArrowLeftIcon size={15} /> : <ArchiveIcon size={15} />}</span>
            {archiveLabel}
          </button>
          <div className="sb-foot-version mono">Oort v{version}</div>
        </div>
      </Popover>
    </div>
  );
}
