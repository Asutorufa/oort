import { useEffect } from "react";
import { markSessionRead } from "../../../api/automation";
import type { SessionAutomation, SessionDetail } from "../../../api/types";
import type { T } from "../../../i18n";

/** Opening the chat of an unattended run reads it, on every device. */
export function useAutomationRead(detail: SessionDetail | null | undefined, visible: boolean, onRead: () => void) {
  const id = detail?.automation?.unread && detail.automation.status !== "running" && visible ? detail.id : null;
  useEffect(() => {
    if (!id) return;
    const read = () => {
      if (!document.hidden) void markSessionRead(id).then(onRead, () => {});
    };
    read();
    document.addEventListener("visibilitychange", read);
    return () => document.removeEventListener("visibilitychange", read);
    // `onRead` may be a new function on every render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id]);
}

export function automationPlaceholder(t: T, run: SessionAutomation): string {
  if (run.source === "schedule") return t("auto.followSchedule");
  return run.entity_key ? t("auto.followEntity", { entity: run.entity_key }) : t("auto.followTrigger");
}
