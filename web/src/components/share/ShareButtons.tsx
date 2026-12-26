import type { ShareKind } from "../../api/share";
import { ShareIcon, UploadIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { openShare } from "./events";

/** Opens the import dialog; for the headers of lists. */
export function ImportShareButton({ className = "head-action" }: { className?: string }) {
  const t = useT();
  return (
    <button type="button" className={className} title={t("share.import.title")} onClick={() => openShare({ type: "import" })}>
      <UploadIcon size={14} />
      {t("share.import")}
    </button>
  );
}

/** Shares one bot, preset or prompt template. */
export function ShareBundleButton({ kind, id, name, className = "btn small", iconOnly }: { kind: ShareKind; id: string; name: string; className?: string; iconOnly?: boolean }) {
  const t = useT();
  return (
    <button type="button" className={className} title={t("share.action")} aria-label={t("share.bundle.title", { name })} onClick={() => openShare({ type: "bundle", kind, id, name })}>
      <ShareIcon size={13} />
      {!iconOnly && t("share.action")}
    </button>
  );
}

/** The entry of a chat's menu that opens the share dialog. */
export function ShareMenuItem({ sessionId, title, accent, icon, onPick }: { sessionId: string; title: string; accent?: string; icon?: boolean; onPick: () => void }) {
  const t = useT();
  return (
    <button
      type="button"
      role="menuitem"
      className="menu-item"
      onClick={() => {
        onPick();
        openShare({ type: "conversation", sessionId, title, accent });
      }}
    >
      {icon && <ShareIcon size={14} />}
      {icon ? <span className="menu-item-label">{t("share.action")}</span> : t("share.action")}
    </button>
  );
}
