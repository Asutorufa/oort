import { EditNoteIcon, PlayIcon } from "../../../brand/Icons";
import type { SessionMode } from "../../../api/types";
import { useT } from "../../../i18n";
import { Select } from "../../ui";

const MODES: SessionMode[] = ["act", "plan"];
const icon = (mode: SessionMode) => (mode === "plan" ? <EditNoteIcon size={15} /> : <PlayIcon size={15} />);

/** Act or Plan (#201), one of the composer's dropdowns. Shift+Tab switches too. */
export function ModeSwitch({ mode, disabled, onChange }: { mode: SessionMode; disabled?: boolean; onChange: (mode: SessionMode) => void }) {
  const t = useT();
  const label = t("plan.modeButton", { mode: t(`plan.${mode}`) });
  return (
    <Select<SessionMode>
      variant="tool"
      placement="top"
      className={`mode-select ${mode}`}
      ariaLabel={label}
      title={t(mode === "plan" ? "plan.planHint" : "plan.actHint")}
      disabled={disabled}
      icon={icon(mode)}
      value={mode}
      onChange={(m) => m !== mode && onChange(m)}
      renderValue={() => label}
      options={MODES.map((m) => ({
        value: m,
        icon: icon(m),
        label: (
          <span className="mode-option">
            {t(`plan.${m}`)}
            {m !== mode && <kbd className="pop-kbd">Shift+Tab</kbd>}
          </span>
        ),
        description: t(`plan.${m}Desc`),
      }))}
    />
  );
}
