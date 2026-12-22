import { useEffect, useState } from "react";
import { errorText, sessions } from "../../api";
import { ApiError } from "../../api/client";
import { EyeOffIcon, TrashIcon } from "../../brand/Icons";
import { useT } from "../../i18n";

/** Under the header of a private chat (#278): what is not kept, and the button that erases it. */
export function PrivateBar({ id, onEnded, onError }: { id: string; onEnded: () => void; onError: (message: string) => void }) {
  const t = useT();
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  // The question goes away by itself.
  useEffect(() => {
    if (!asking) return;
    const timer = window.setTimeout(() => setAsking(false), 5000);
    return () => window.clearTimeout(timer);
  }, [asking]);

  const end = async () => {
    if (!asking) return setAsking(true);
    setBusy(true);
    try {
      await sessions.remove(id);
      onEnded();
    } catch (e) {
      // Expired in the meantime.
      if (e instanceof ApiError && e.status === 404) return onEnded();
      onError(errorText(e));
      setAsking(false);
      setBusy(false);
    }
  };

  return (
    <div className="private-bar" role="note" title={t("private.barDetail")}>
      <EyeOffIcon size={14} />
      <span className="private-bar-text">
        <b>{t("private.bar")}</b>
        <span>{t("private.barDetail")}</span>
      </span>
      <button type="button" className={`btn small ${asking ? "danger" : ""}`} title={t("private.endHint")} disabled={busy} onClick={() => void end()}>
        <TrashIcon size={12} />
        {t(asking ? "private.endConfirm" : "private.end")}
      </button>
    </div>
  );
}
