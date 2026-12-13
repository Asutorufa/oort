/** Small fields of Settings → Notifications & Channels (#98). */
import { useEffect, useState } from "react";
import { Checkbox } from "../../components/ui";
import { useT } from "../../i18n";
import { notifyPermission, setNotifyPrefs, useNotifyPrefs } from "../../lib/desktopNotify";

/** A text field that saves when it loses focus (or on Enter). */
export function BlurInput({
  value,
  onSave,
  mono,
  invalid,
  ariaLabel,
  placeholder,
  type = "text",
}: {
  value: string;
  onSave: (v: string) => void;
  mono?: boolean;
  invalid?: boolean;
  ariaLabel: string;
  placeholder?: string;
  type?: "text" | "password";
}) {
  const [text, setText] = useState(value);
  useEffect(() => setText(value), [value]);
  return (
    <input
      className={`ch-input ${mono ? "mono" : ""} ${invalid ? "invalid" : ""}`}
      type={type}
      value={text}
      aria-label={ariaLabel}
      aria-invalid={invalid || undefined}
      placeholder={placeholder}
      autoComplete="off"
      spellCheck={false}
      onChange={(e) => setText(e.target.value)}
      onBlur={() => text !== value && onSave(text)}
      onKeyDown={(e) => e.key === "Enter" && (e.target as HTMLInputElement).blur()}
    />
  );
}

/** Browser popups for this device (`desktopNotify`), asked for on the click itself. */
export function BrowserPopup() {
  const t = useT();
  const prefs = useNotifyPrefs();
  const [permission, setPermission] = useState(notifyPermission);
  const blocked = permission === "denied" || permission === "unsupported";
  const toggle = async (next: boolean) => {
    if (!next) return setNotifyPrefs({ enabled: false });
    const result = permission === "default" ? await Notification.requestPermission() : notifyPermission();
    setPermission(result);
    setNotifyPrefs({ enabled: result === "granted", scope: "hidden" });
  };
  return (
    <div className="ch-field">
      <span className="ch-label">{t("ch.browserPopup")}</span>
      <div className="ch-box">
        <span>{blocked ? t("ch.popupBlocked") : t("ch.whenUnfocused")}</span>
        <Checkbox checked={prefs.enabled && !blocked} disabled={blocked} onChange={(v) => void toggle(v)} ariaLabel={t("ch.browserPopup")} />
      </div>
    </div>
  );
}
