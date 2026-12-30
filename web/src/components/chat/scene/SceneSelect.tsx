import { useI18n } from "../../../i18n";
import { Select, type Option } from "../../ui";
import { isPluginScene, SCENES, type ScenePreference } from "./scenes";
import { useScenes } from "./usePluginScenes";

/** `plugin`: where it comes from. */
type Choice = { id: ScenePreference; label: string; swatch: string; plugin?: string };

/** Every scene there is to choose, and `chosen` even when its plugin is off or gone. */
export function useSceneChoices(chosen: ScenePreference | null): Choice[] {
  const { t } = useI18n();
  const { scenes } = useScenes();
  const choices: Choice[] = [
    { id: "off", label: t("scene.off"), swatch: "off" },
    { id: "auto", label: t("scene.auto"), swatch: "auto" },
    ...SCENES.map(({ id }) => ({ id, label: t(`scene.${id}`), swatch: id })),
    ...(scenes ?? []).flatMap(({ id, page }) => (page && id !== "own" ? [{ id, label: page.name, swatch: "plugin", plugin: id.slice("plugin:".length) }] : [])),
  ];
  // It comes back with its plugin.
  if (scenes && chosen && isPluginScene(chosen) && !choices.some((c) => c.id === chosen)) {
    const name = chosen.slice("plugin:".length);
    choices.push({ id: chosen, label: t("scene.missing", { name }), swatch: "off" });
  }
  return choices;
}

/** Picks a scene. With `inherit`, a first entry of that name stands for none of its own. */
export function SceneSelect<V extends ScenePreference | null>({ value, onChange, inherit }: { value: V; onChange: (v: V) => void; inherit?: null extends V ? string : never }) {
  const { t } = useI18n();
  const options: Option<ScenePreference | "">[] = useSceneChoices(value).map((c) => ({ value: c.id, label: c.label, tag: c.plugin, icon: <span className={`scene-swatch ${c.swatch}`} /> }));
  if (inherit) options.unshift({ value: "", label: inherit, icon: <span className="scene-swatch off" /> });
  return <Select<ScenePreference | ""> className="look-select" align="end" ariaLabel={t("scene.title")} value={value ?? ""} options={options} onChange={(v) => onChange((v || null) as V)} />;
}
