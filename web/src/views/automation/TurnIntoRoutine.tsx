// "Turn into routine" (#258): a chat's conversation drafted into a schedule, reviewed in the
// ordinary new-schedule dialog and saved as an ordinary schedule.
import { AnimatePresence } from "motion/react";
import { useState, type ReactNode } from "react";
import { errorText } from "../../api";
import { schedules, type ScheduleDraft } from "../../api/automation";
import { useToast } from "../../components/common/Toast";
import { navigate } from "../../hooks/useHashRoute";
import { useT } from "../../i18n";
import { ScheduleDialog } from "./ScheduleDialog";

export function useTurnIntoRoutine(sessionId: string): { start: () => Promise<void>; busy: boolean; dialog: ReactNode } {
  const t = useT();
  const toast = useToast();
  const [busy, setBusy] = useState(false);
  const [draft, setDraft] = useState<ScheduleDraft | null>(null);
  const start = async () => {
    if (busy) return;
    setBusy(true);
    try {
      setDraft(await schedules.draftFromSession(sessionId));
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setBusy(false);
    }
  };
  const dialog = (
    <AnimatePresence>
      {draft && (
        <ScheduleDialog
          key="routine"
          draft={draft}
          onClose={() => setDraft(null)}
          onSaved={(s) => {
            setDraft(null);
            toast(t("sched.created", { name: s.name }), "ok", { onClick: () => navigate("schedules", s.id) });
          }}
        />
      )}
    </AnimatePresence>
  );
  return { start, busy, dialog };
}
