import { useId } from "react";
import type { SessionNotice } from "../../api/types";
import { AlertIcon, InfoIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { CopyButton } from "./MessageActions";
import { isLongNotice } from "./notices";
import type { Folds } from "./WorkSegment";

/** Something that came up between the messages: a warning, a rerouted model, a refused setting. */
export function NoticeRow({ notice, folds }: { notice: SessionNotice; folds: Folds }) {
  const t = useT();
  const textId = useId();
  const text =
    notice.kind === "thinking_adjusted" && notice.meta
      ? t("reasoning.adjusted", { asked: t(`reasoning.${notice.meta.asked}`), sent: t(`reasoning.${notice.meta.sent}`) })
      : notice.message;
  const long = isLongNotice(text);
  const foldId = `notice:${notice.id}`;
  const open = !long || !!folds.open[foldId];
  const Icon = notice.level === "warning" ? AlertIcon : InfoIcon;
  return (
    <div className={`session-notice ${notice.level}`} role="note">
      <Icon size={15} />
      <div className="session-notice-body">
        <p id={textId} className={open ? undefined : "clamped"}>
          {text}
        </p>
        {long && (
          <button type="button" className="session-notice-more" aria-expanded={open} aria-controls={textId} onClick={() => folds.set(foldId, !open)}>
            {t(open ? "common.hideDetails" : "common.showDetails")}
          </button>
        )}
      </div>
      <CopyButton text={text} iconOnly />
    </div>
  );
}
