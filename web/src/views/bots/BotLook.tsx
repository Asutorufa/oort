import { SceneSelect } from "../../components/chat/scene/SceneSelect";
import type { BotScene, ScenePreference } from "../../components/chat/scene/scenes";
import { AccentSelect } from "../../components/common/AccentSelect";
import { Switch } from "../../components/ui";
import { useT } from "../../i18n";
import type { ThemeName } from "../../theme/ThemeProvider";
import { ScenePage } from "./ScenePage";

export interface Look {
  /** `null`: that of the app. */
  accent: ThemeName | null;
  chat_scene: BotScene | null;
  /** The page of its own scene; `null`: the one every bot has. */
  scene_html: string | null;
}

/** How the chats of a bot look (#309): its colors, and its own scene or another one. */
export function BotLook({ value, onChange }: { value: Look; onChange: (v: Look) => void }) {
  const t = useT();
  const { chat_scene, scene_html } = value;
  return (
    <section className="ev-card">
      <h4>{t("bots.look")}</h4>
      <p className="muted">{t("bots.lookHint")}</p>
      <Switch size="sm" label={t("bots.ownScene")} description={t(scene_html ? "bots.ownScene.made" : "bots.ownScene.standard")} checked={chat_scene === "own"} onChange={(on) => onChange({ ...value, chat_scene: on ? "own" : null })} />
      {scene_html && (
        <div className="scene-made">
          <ScenePage html={scene_html} />
          <button type="button" className="btn small" onClick={() => onChange({ ...value, scene_html: null })}>
            {t("bots.ownScene.reset")}
          </button>
        </div>
      )}
      {chat_scene !== "own" && (
        <div className="ev-field">
          <span>{t("scene.title")}</span>
          <SceneSelect<ScenePreference | null> value={chat_scene} onChange={(scene) => onChange({ ...value, chat_scene: scene })} inherit={t("bots.lookDefault")} />
        </div>
      )}
      <div className="ev-field">
        <span>{t("settings.accent")}</span>
        <AccentSelect<ThemeName | null> value={value.accent} onChange={(accent) => onChange({ ...value, accent })} inherit={t("bots.lookDefault")} />
      </div>
    </section>
  );
}
