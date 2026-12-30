import { setScenePreference, useScenePreference } from "../../components/chat/scene/preference";
import { SceneSelect } from "../../components/chat/scene/SceneSelect";
import { useI18n } from "../../i18n";
import { Row } from "./Row";

/** The animated scene over the chat (#309): off, by season, built in, or a plugin's. */
export function ChatSceneRow() {
  const { t } = useI18n();
  return (
    <Row title={t("scene.title")} hint={t("scene.desc")}>
      <SceneSelect value={useScenePreference()} onChange={setScenePreference} />
    </Row>
  );
}
