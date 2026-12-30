import { useI18n } from "../../i18n";
import { THEMES, type ThemeName } from "../../theme/ThemeProvider";
import { Select, type Option } from "../ui";

/** Picks an accent theme. With `inherit`, a first entry of that name stands for none of its own. */
export function AccentSelect<V extends ThemeName | null>({ value, onChange, inherit }: { value: V; onChange: (v: V) => void; inherit?: null extends V ? string : never }) {
  const { t } = useI18n();
  const options: Option<ThemeName | "">[] = THEMES.map((th) => ({ value: th.id, label: t(th.label), icon: <span className={`accent-swatch ${th.id}`} /> }));
  if (inherit) options.unshift({ value: "", label: inherit, icon: <span className="scene-swatch off" /> });
  return <Select<ThemeName | ""> className="look-select" align="end" ariaLabel={t("settings.accent")} value={value ?? ""} options={options} onChange={(v) => onChange((v || null) as V)} />;
}
