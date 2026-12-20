// "Refresh tools & prompt": an idle chat's frozen prefix rebuilt from the latest tools, bot
// and prompt, after a warning that the next turn pays for a fresh prompt cache.
import { AnimatePresence } from "motion/react";
import { useCallback, useState, type ReactNode } from "react";
import { errorText, sessions } from "../../api";
import type { SessionDetail } from "../../api/types";
import { AlertIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { refreshSummary } from "../../lib/refreshPrefix";
import { ConfirmModal } from "../common";
import { useToast } from "../common/Toast";

/** Oort's own top-level chats only: external agents and subagents keep their prefix. */
export const canRefreshPrefix = (d: SessionDetail | null | undefined): boolean => !!d && !d.acp && !d.lineage.parent_session_id;

export function useRefreshPrefix(
  detail: SessionDetail | null,
  refresh: () => Promise<void>,
): { ask?: () => void; busy: boolean; dialog: ReactNode } {
  const t = useT();
  const toast = useToast();
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const id = detail?.id;
  const run = useCallback(async () => {
    if (!id) return;
    setOpen(false);
    setBusy(true);
    try {
      const r = await sessions.refreshPrefix(id);
      await refresh();
      toast(refreshSummary(t, r), "ok");
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setBusy(false);
    }
  }, [id, refresh, toast, t]);
  const dialog = (
    <AnimatePresence>
      {open && (
        <ConfirmModal
          key="refresh-prefix"
          title={t("refresh.title")}
          body={
            <>
              <p>{t("refresh.body")}</p>
              <p className="refresh-warn">{t("refresh.costWarning")}</p>
            </>
          }
          confirmLabel={t("refresh.confirm")}
          cancelLabel={t("common.cancel")}
          danger={false}
          icon={<AlertIcon size={18} />}
          onConfirm={() => void run()}
          onClose={() => setOpen(false)}
        />
      )}
    </AnimatePresence>
  );
  const ask = useCallback(() => {
    if (!busy) setOpen(true);
  }, [busy]);
  return { ask: canRefreshPrefix(detail) ? ask : undefined, busy, dialog };
}
