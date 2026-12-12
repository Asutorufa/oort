import { useState } from "react";
import { errorText, sessions } from "../../api";
import type { CardStatus, MissionSessionCard, PendingRequest } from "../../api/missionControl";
import type { T } from "../../i18n";

export type DrawerTab = "activity" | "diff" | "usage";

export interface CardActions {
  /** Opens the Quick Inspector on a tab. */
  inspect: (id: string, tab?: DrawerTab) => void;
  openChat: (id: string) => void;
  onError: (message: string) => void;
}

/** `Native · sonnet-4`, `Codex App-Server`, `ACP · Claude Code`. */
export function backendLabel(t: T, c: MissionSessionCard): string {
  if (c.protocol === "codex_app_server") return t("mc.badge.codex");
  if (c.protocol === "acp") return t("mc.badge.acp", { name: c.agent_name ?? "agent" });
  return t("mc.badge.native", { model: c.model });
}

/** What a running card says it is doing. */
export function activityLabel(t: T, c: MissionSessionCard): string | null {
  if (!c.sub_status) return c.step ?? null;
  const known = `mc.sub.${c.sub_status}`;
  const label = t(known as Parameters<T>[0]);
  return label === known ? c.sub_status : label;
}

/** Runs a card action, reporting a failure to the board. */
export function useAction(onError: (m: string) => void) {
  const [busy, setBusy] = useState(false);
  const run = async (f: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await f();
    } catch (e) {
      onError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return { busy, run };
}

/** Answers a yes/no request. */
export const decide = (id: string, r: Pick<PendingRequest, "request_id">, approve: boolean) =>
  sessions.input(
    id,
    approve
      ? { type: "approval", call_id: r.request_id, decision: "approve" }
      : { type: "approval", call_id: r.request_id, decision: "deny", reason: "The user declined." },
  );

export const STATUS_DOT: Record<CardStatus, string> = {
  needs_approval: "warn",
  running: "ok",
  idle: "ok",
  halted: "danger",
};
