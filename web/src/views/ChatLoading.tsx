import { MenuIcon } from "../brand/Icons";
import { Empty } from "../components/common";
import { useT } from "../i18n";

/** A chat that is not there yet; `message` says why, once there is something to say. */
export function ChatLoading({ message, onOpenMenu }: { message: string | null; onOpenMenu?: () => void }) {
  const t = useT();
  return (
    <div className="chat-loading">
      <header className="chat-top">
        <div className="chat-top-left">
          {onOpenMenu && (
            <button type="button" className="insp-icon mobile-menu-btn" onClick={onOpenMenu} aria-label={t("sidebar.openMenu")} title={t("sidebar.openMenu")}>
              <MenuIcon size={17} />
            </button>
          )}
        </div>
      </header>
      {message && <Empty>{message}</Empty>}
    </div>
  );
}
