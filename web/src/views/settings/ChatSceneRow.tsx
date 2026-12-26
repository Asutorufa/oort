import { setScenePreference, useScenePreference } from "../../components/chat/scene/preference";
import { isPluginScene, SCENES, type ScenePreference } from "../../components/chat/scene/scenes";
import { useScenes } from "../../components/chat/scene/usePluginScenes";
import { useI18n } from "../../i18n";
import { Row } from "./Row";

/** The animated scene over the chat (#309): off, by season, built in, or a plugin's. */
export function ChatSceneRow() {
  const { t } = useI18n();
  const preference = useScenePreference();
  const { scenes } = useScenes();
  const choices: { id: ScenePreference; label: string; swatch: string; title?: string }[] = [
    { id: "off", label: t("scene.off"), swatch: "off" },
    { id: "auto", label: t("scene.auto"), swatch: "auto" },
    ...SCENES.map(({ id }) => ({ id, label: t(`scene.${id}`), swatch: id })),
    ...(scenes ?? []).flatMap(({ id, plugin }) => (plugin ? [{ id, label: plugin.name, swatch: "plugin", title: id.slice("plugin:".length) }] : [])),
  ];
  // Its plugin is off or gone; it comes back with it.
  if (scenes && isPluginScene(preference) && !choices.some((c) => c.id === preference)) {
    const name = preference.slice("plugin:".length);
    choices.push({ id: preference, label: t("scene.missing", { name }), swatch: "off", title: name });
  }
  return (
    <Row title={t("scene.title")} hint={t("scene.desc")}>
      <div className="accent-cards" role="radiogroup" aria-label={t("scene.title")}>
        {choices.map((c) => (
          <button key={c.id} type="button" role="radio" aria-checked={preference === c.id} title={c.title} className={`accent-card ${preference === c.id ? "on" : ""}`} onClick={() => setScenePreference(c.id)}>
            <span className={`scene-swatch ${c.swatch}`} />
            {c.label}
          </button>
        ))}
      </div>
    </Row>
  );
}
