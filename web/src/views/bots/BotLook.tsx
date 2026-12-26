import { SceneCards } from "../../components/chat/scene/SceneCards";
import type { ScenePreference } from "../../components/chat/scene/scenes";
import { AccentCards } from "../../components/common/AccentCards";
import { useT } from "../../i18n";
import type { ThemeName } from "../../theme/ThemeProvider";

export interface Look {
  /** `null`: that of the app. */
  accent: ThemeName | null;
  chat_scene: ScenePreference | null;
}

/** How the chats of a bot look (#309): its colors and its scene. */
export function BotLook({ value, onChange }: { value: Look; onChange: (v: Look) => void }) {
  const t = useT();
  return (
    <section className="ev-card">
      <h4>{t("bots.look")}</h4>
      <p className="muted">{t("bots.lookHint")}</p>
      <div className="ev-field">
        <span>{t("settings.accent")}</span>
        <AccentCards<ThemeName | null> value={value.accent} onChange={(accent) => onChange({ ...value, accent })} inherit={t("bots.lookDefault")} />
      </div>
      <div className="ev-field">
        <span>{t("scene.title")}</span>
        <SceneCards<ScenePreference | null> value={value.chat_scene} onChange={(chat_scene) => onChange({ ...value, chat_scene })} inherit={t("bots.lookDefault")} />
      </div>
    </section>
  );
}
