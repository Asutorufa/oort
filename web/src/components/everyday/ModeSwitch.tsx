import { SegmentedControl } from "../ui";
import { useT } from "../../i18n";
import { setAdvanced, setUiMode, useUiMode, type UiMode } from "../../lib/uiMode";

/**
 * The chat header's Everyday / Workbench switch and the Advanced toggle (#255). Shown only in
 * Everyday mode: Workbench keeps its header exactly as it was (the switch back lives in the
 * sidebar footer, Settings → General and the command palette).
 */
export function EverydayHeaderControls({ compact = false }: { compact?: boolean }) {
  const t = useT();
  const { mode, advanced } = useUiMode();
  if (mode !== "everyday") return null;
  return (
    <div className="ev-head-controls">
      {!compact && (
        <SegmentedControl<UiMode>
          size="sm"
          ariaLabel={t("everyday.mode.label")}
          value={mode}
          onChange={setUiMode}
          options={[
            { value: "everyday", label: t("everyday.mode.everyday") },
            { value: "workbench", label: t("everyday.mode.workbench") },
          ]}
        />
      )}
      <button
        type="button"
        className={`btn ghost small ev-advanced ${advanced ? "on" : ""}`}
        aria-pressed={advanced}
        title={t("everyday.advancedHint")}
        onClick={() => setAdvanced(!advanced)}
      >
        {t("everyday.advanced")}
      </button>
    </div>
  );
}
