/** Where the Notification Center opens from: the bell in the sidebar's header, or above the gear in the folded rail (#98). */
import { BellIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { openCenter, useCenter } from "./store";

/** The bell, with the unread count over its corner. */
export function NotificationsBell({ onBeforeOpen }: { onBeforeOpen?: () => void }) {
  const t = useT();
  const { counts, open } = useCenter();
  return (
    <button
      type="button"
      className={`sb-icon nc-trigger nc-rail-btn ${open ? "active" : ""}`}
      aria-label={t("nc.open", { count: counts.unread })}
      aria-expanded={open}
      title={t("nav.notifications")}
      onClick={(e) => {
        onBeforeOpen?.();
        openCenter(e.currentTarget);
      }}
    >
      <BellIcon size={16} />
      {counts.unread > 0 && <span className="nc-rail-badge mono">{counts.unread > 99 ? "99+" : counts.unread}</span>}
    </button>
  );
}
