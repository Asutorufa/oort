import { useT } from "../../i18n";
import { setAdvanced, useUiMode } from "../../lib/uiMode";

/**
 * The chat header's Advanced toggle (#255). Shown only in Everyday mode: Workbench keeps its
 * header exactly as it was. Switching modes lives in the sidebar footer, Settings → General
 * and the command palette.
 */
export function EverydayHeaderControls() {
  const t = useT();
  const { mode, advanced } = useUiMode();
  if (mode !== "everyday") return null;
  return (
    <div className="ev-head-controls">
      <button
        type="button"
        className={`btn ghost small ev-advanced ${advanced ? "on" : ""}`}
        aria-pressed={advanced}
        title={t("everyday.advancedHint")}
        onClick={() => setAdvanced(!advanced)}
      >
        <span className="ev-adv-dot" aria-hidden="true" />
        {t("everyday.advanced")}
      </button>
    </div>
  );
}
