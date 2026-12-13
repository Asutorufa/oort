/** Where the Notification Center opens from: the sidebar's bottom left, expanded or folded (#98). */
import { BellIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { openCenter, useCenter } from "./store";

/** Above Settings in the expanded sidebar (and in the phone drawer). */
export function SidebarNotificationsButton({ onBeforeOpen }: { onBeforeOpen?: () => void }) {
  const t = useT();
  const { counts, open } = useCenter();
  return (
    <button
      type="button"
      className={`sb-settings nc-trigger nc-sidebar-btn ${open ? "active" : ""}`}
      aria-label={t("nc.open", { count: counts.unread })}
      aria-expanded={open}
      onClick={(e) => {
        onBeforeOpen?.();
        openCenter(e.currentTarget);
      }}
    >
      <BellIcon size={16} />
      <span className="sb-settings-label">{t("nav.notifications")}</span>
      {counts.unread > 0 && <span className="nc-badge mono">{counts.unread}</span>}
    </button>
  );
}

/** Above the gear in the folded rail: the bell, with the unread count over its corner. */
export function RailNotificationsButton() {
  const t = useT();
  const { counts, open } = useCenter();
  return (
    <button
      type="button"
      className={`sb-icon nc-trigger nc-rail-btn ${open ? "active" : ""}`}
      aria-label={t("nc.open", { count: counts.unread })}
      aria-expanded={open}
      title={t("nav.notifications")}
      onClick={(e) => openCenter(e.currentTarget)}
    >
      <BellIcon size={16} />
      {counts.unread > 0 && <span className="nc-rail-badge mono">{counts.unread > 99 ? "99+" : counts.unread}</span>}
    </button>
  );
}
