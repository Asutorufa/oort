import type { SessionAutomation } from "../../../api/types";
import type { T } from "../../../i18n";

// Reading an unattended run's chat when it is opened: `useSessionAttention` (#98).

export function automationPlaceholder(t: T, run: SessionAutomation): string {
  if (run.source === "schedule") return t("auto.followSchedule");
  return run.entity_key ? t("auto.followEntity", { entity: run.entity_key }) : t("auto.followTrigger");
}
