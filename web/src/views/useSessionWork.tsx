import { AnimatePresence } from "motion/react";
import { useCallback, useMemo, useState, type ReactNode } from "react";
import { errorText, sessions } from "../api";
import type { PlanHandoff } from "../api/handoff";
import type { CommandInfo, InputRequest, PlanStep, SessionDetail, SessionMode } from "../api/types";
import { HandoffDialog } from "../components/chat/handoff/HandoffDialog";
import type { useRefreshPrefix } from "../components/chat/RefreshPrefix";
import { ReturnDialog } from "../components/chat/handoff/ReturnDialog";
import { approvalOf } from "../components/chat/plan/drafts";
import type { PlanReviewEnv } from "../components/chat/plan/context";
import { useToast } from "../components/common/Toast";
import { useT } from "../i18n";
import { isPrivateSession } from "../lib/privateChat";
import { placeOfSession } from "../lib/place";
import { canPlan, lastApproved, modeOf, parsePlan, PROPOSE_PLAN, type PlanPreview } from "../lib/plan";

/** Plan and Act mode (#201) and handoffs (#200) of the open chat. */
export function useSessionWork({
  id,
  detail,
  planSteps,
  send,
  refresh,
  onListChanged,
  openFile,
  refreshPrefix,
}: {
  id: string;
  detail: SessionDetail | null;
  planSteps: PlanStep[] | null | undefined;
  send: (input: InputRequest) => Promise<void>;
  refresh: () => Promise<void>;
  onListChanged: () => void;
  openFile: (path: string) => void;
  /** "Refresh tools & prompt" (`/refresh`), whose dialog is shown with the others. */
  refreshPrefix?: ReturnType<typeof useRefreshPrefix>;
}) {
  const t = useT();
  const toast = useToast();
  const [dialog, setDialog] = useState<{ kind: "handoff"; plan?: PlanHandoff & { version: number } } | { kind: "return" } | null>(null);
  /** Shown at once, until the session says so itself. */
  const [switching, setSwitching] = useState<SessionMode | null>(null);

  const changed = useCallback(() => {
    void refresh();
    onListChanged();
  }, [refresh, onListChanged]);

  const mode = switching ?? (detail ? modeOf(detail) : "act");
  const planCapable = !!detail && canPlan(detail);
  const setMode = useCallback(
    async (next: SessionMode) => {
      setSwitching(next);
      try {
        await sessions.setMode(id, next);
        await refresh();
        onListChanged();
        toast(t(next === "plan" ? "plan.switchedPlan" : "plan.switchedAct"));
      } catch (e) {
        toast(errorText(e), "error");
        throw e;
      } finally {
        setSwitching(null);
      }
    },
    [id, refresh, onListChanged, toast, t],
  );
  const switchMode = (next: SessionMode) => {
    if (next !== mode && !switching) void setMode(next).catch(() => {});
  };

  const approvals = detail?.pending_approvals;
  const subagent = !!detail?.lineage.parent_session_id;
  const canHandOff = !!detail && !subagent && !detail.ephemeral && !detail.handoff?.workspace_locked;
  const openHandoff = useCallback(() => {
    // A plan waiting for its review goes along, as the user left it.
    const waiting = (approvals ?? []).find((a) => a.call.name === PROPOSE_PLAN);
    const plan = waiting && parsePlan(waiting.call.arguments);
    setDialog({
      kind: "handoff",
      plan: waiting && plan ? { call_id: waiting.call.id, review: approvalOf(waiting.call.id, plan), version: (waiting.preview as PlanPreview | undefined)?.version ?? 1 } : undefined,
    });
  }, [approvals]);
  const refreshAsk = refreshPrefix?.ask;
  const commands = useMemo<CommandInfo[]>(() => {
    const cmd = (name: string, description: string, argument_hint: string | null): CommandInfo => ({ name, kind: "command", description, argument_hint, subagent: false, needs_session: true });
    return [
      ...(planCapable ? [cmd("plan", t("plan.cmd.plan"), "[message]"), cmd("act", t("plan.cmd.act"), "[message]")] : []),
      ...(subagent || isPrivateSession(id) ? [] : [cmd("handoff", t("handoff.cmd"), null)]),
      ...(refreshAsk ? [cmd("refresh", t("cmd.desc.refresh"), null)] : []),
    ];
  }, [id, planCapable, subagent, refreshAsk, t]);
  /** Runs `/plan`, `/act`, `/handoff` or `/refresh`; `false` for any other command. */
  const command = async (name: string, args: string): Promise<boolean> => {
    if (!commands.some((c) => c.name === name)) return false;
    if (name === "refresh") {
      refreshAsk?.();
      return true;
    }
    if (name === "handoff") {
      if (canHandOff) openHandoff();
      else toast(t("handoff.lockedHint"), "error");
      return true;
    }
    if (name !== mode) await setMode(name as SessionMode);
    if (args) await send({ type: "steer", text: args });
    return true;
  };

  const raw = detail?.raw;
  const approvedCall = useMemo(() => (raw ? (lastApproved(raw)?.callId ?? null) : null), [raw]);
  const policy = detail?.approval_policy ?? "auto_readonly";
  const lineage = detail?.lineage;
  const canIsolate = !!lineage && !isPrivateSession(id) && !lineage.worktree && !placeOfSession(lineage) && !!(lineage.workspace_root || lineage.project_id);
  const planEnv = useMemo<PlanReviewEnv>(() => {
    const plans = (approvals ?? []).filter((a) => a.call.name === PROPOSE_PLAN);
    const pending = new Map(plans.map((a) => [a.call.id, a.preview as PlanPreview | undefined]));
    return {
      pending,
      policy,
      steps: planSteps ?? null,
      approvedCall,
      canIsolate,
      canHandOff,
      resolve: async (callId, req) => {
        await sessions.resolvePlan(id, callId, req);
        changed();
      },
      handOff: openHandoff,
      openFile,
    };
  }, [id, approvals, policy, planSteps, approvedCall, canIsolate, canHandOff, changed, openHandoff, openFile]);

  const peers = detail?.handoff;
  const handoffPeers = useMemo(() => ({ titles: new Map([...(peers?.parent ? [peers.parent] : []), ...(peers?.children ?? [])].map((p) => [p.session_id, p.title])), openFile }), [peers, openFile]);

  const dialogs: ReactNode = (
    <AnimatePresence>
      {detail && dialog?.kind === "handoff" && <HandoffDialog key="handoff" detail={detail} plan={dialog.plan} onClose={() => setDialog(null)} onDone={changed} />}
      {detail?.handoff && dialog?.kind === "return" && <ReturnDialog key="return" detail={detail} view={detail.handoff} onClose={() => setDialog(null)} onDone={changed} />}
    </AnimatePresence>
  );
  const allDialogs: ReactNode = (
    <>
      {dialogs}
      {refreshPrefix?.dialog}
    </>
  );
  return {
    mode,
    planCapable,
    switchMode,
    toggleMode: () => switchMode(mode === "plan" ? "act" : "plan"),
    switching: switching !== null,
    commands,
    command,
    planEnv,
    handoffPeers,
    canHandOff,
    openHandoff,
    openReturn: () => setDialog({ kind: "return" }),
    changed,
    dialogs: allDialogs,
  };
}

export type SessionWork = ReturnType<typeof useSessionWork>;
