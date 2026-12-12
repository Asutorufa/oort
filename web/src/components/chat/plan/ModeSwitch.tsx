import type { SessionMode } from "../../../api/types";
import { useViewport } from "../../../hooks/useViewport";
import { useT } from "../../../i18n";
import { SegmentedControl } from "../../ui";

/** Act or Plan (#201), beside the composer's tools. Shift+Tab switches too. */
export function ModeSwitch({ mode, disabled, onChange }: { mode: SessionMode; disabled?: boolean; onChange: (mode: SessionMode) => void }) {
  const t = useT();
  const { isPhone } = useViewport();
  // A phone's toolbar has room for the mode in force; a tap switches.
  if (isPhone)
    return (
      <button type="button" className={`tool-btn mode-toggle ${mode}`} disabled={disabled} aria-label={`${t("plan.modeAria")}: ${t(`plan.${mode}`)}`} onClick={() => onChange(mode === "plan" ? "act" : "plan")}>
        {t(`plan.${mode}`)}
      </button>
    );
  return (
    <span className="mode-switch-wrap" title={t(mode === "plan" ? "plan.planHint" : "plan.actHint")}>
      <SegmentedControl<SessionMode>
        size="sm"
        className={`mode-switch ${mode}`}
        ariaLabel={t("plan.modeAria")}
        value={mode}
        disabled={disabled}
        onChange={onChange}
        options={[
          { value: "act", label: t("plan.act") },
          { value: "plan", label: t("plan.plan") },
        ]}
      />
    </span>
  );
}
