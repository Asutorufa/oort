import { useI18n } from "../../../i18n";
import { isPluginScene, SCENES, type ScenePreference } from "./scenes";
import { useScenes } from "./usePluginScenes";

type Choice<V> = { id: V; label: string; swatch: string; title?: string };

/** Every scene there is to choose, and `chosen` even when its plugin is off or gone. */
export function useSceneChoices(chosen: ScenePreference | null): Choice<ScenePreference>[] {
  const { t } = useI18n();
  const { scenes } = useScenes();
  const choices: Choice<ScenePreference>[] = [
    { id: "off", label: t("scene.off"), swatch: "off" },
    { id: "auto", label: t("scene.auto"), swatch: "auto" },
    ...SCENES.map(({ id }) => ({ id, label: t(`scene.${id}`), swatch: id })),
    ...(scenes ?? []).flatMap(({ id, page }) => (page && id !== "own" ? [{ id, label: page.name, swatch: "plugin", title: id.slice("plugin:".length) }] : [])),
  ];
  // It comes back with its plugin.
  if (scenes && chosen && isPluginScene(chosen) && !choices.some((c) => c.id === chosen)) {
    const name = chosen.slice("plugin:".length);
    choices.push({ id: chosen, label: t("scene.missing", { name }), swatch: "off", title: name });
  }
  return choices;
}

/** One card for each scene. With `inherit`, a first one of that name stands for none of its own. */
export function SceneCards<V extends ScenePreference | null>({ value, onChange, inherit }: { value: V; onChange: (v: V) => void; inherit?: null extends V ? string : never }) {
  const { t } = useI18n();
  const choices: Choice<ScenePreference | null>[] = useSceneChoices(value);
  if (inherit) choices.unshift({ id: null, label: inherit, swatch: "off" });
  return (
    <div className="accent-cards" role="radiogroup" aria-label={t("scene.title")}>
      {choices.map((c) => (
        <button key={c.id ?? ""} type="button" role="radio" aria-checked={value === c.id} title={c.title} className={`accent-card ${value === c.id ? "on" : ""}`} onClick={() => onChange(c.id as V)}>
          <span className={`scene-swatch ${c.swatch}`} />
          {c.label}
        </button>
      ))}
    </div>
  );
}
