import { useI18n } from "../../i18n";
import { THEMES, type ThemeName } from "../../theme/ThemeProvider";

/** One card for each accent theme. With `inherit`, a first one of that name stands for none of its own. */
export function AccentCards<V extends ThemeName | null>({ value, onChange, inherit }: { value: V; onChange: (v: V) => void; inherit?: null extends V ? string : never }) {
  const { t } = useI18n();
  const choices: { id: ThemeName | null; label: string }[] = THEMES.map((th) => ({ id: th.id, label: t(th.label) }));
  if (inherit) choices.unshift({ id: null, label: inherit });
  return (
    <div className="accent-cards" role="radiogroup" aria-label={t("settings.accent")}>
      {choices.map((c) => (
        <button key={c.id ?? ""} type="button" role="radio" aria-checked={value === c.id} className={`accent-card ${value === c.id ? "on" : ""}`} onClick={() => onChange(c.id as V)}>
          {c.id ? <span className={`accent-swatch ${c.id}`} /> : <span className="scene-swatch off" />}
          {c.label}
        </button>
      ))}
    </div>
  );
}
