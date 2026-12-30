import { useEffect, useMemo, useState } from "react";
import { acp, errorText, handoff, presets, providers } from "../../../api";
import type { HandoffBackend, HandoffPreview, HandoffTarget, PlanHandoff } from "../../../api/handoff";
import { APPROVAL_POLICIES, type ApprovalPolicy, type HandoffWorktreeMode, type ReasoningEffort, type SessionDetail } from "../../../api/types";
import { ArrowUpRightIcon, LockIcon, Spinner } from "../../../brand/Icons";
import { navigate } from "../../../hooks/useHashRoute";
import { useResource } from "../../../hooks/useResource";
import { useModelInfo, useReasoning } from "../../../hooks/useModelInfo";
import { useT } from "../../../i18n";
import { modelList } from "../../../lib/modelList";
import { placeOfSession } from "../../../lib/place";
import { Modal } from "../../common";
import { useToast } from "../../common/Toast";
import { Checkbox, SegmentedControl, Select } from "../../ui";
import { splitAcpConfigOptions } from "../AcpConfig";
import { PacketEditor } from "./PacketEditor";
import { BACKEND, usePacket } from "./shared";

interface Target extends HandoffTarget {
  id: string;
  name: string;
  group: "external" | "preset" | "provider";
  /** The model it uses unless told otherwise. */
  model?: string;
}

/** Hands the task of `detail` to another agent (#200), with an approved plan (#201) if given. */
export function HandoffDialog({ detail, plan, onClose, onDone }: { detail: SessionDetail; plan?: PlanHandoff & { version: number }; onClose: () => void; onDone: () => void }) {
  const t = useT();
  const toast = useToast();
  const agentList = useResource(acp.list);
  const presetList = useResource(presets.list);
  const providerList = useResource(providers.list);
  const source: HandoffBackend = detail.handoff?.backend ?? (detail.acp ? (detail.acp.protocol === "codex_app_server" ? "codex_app_server" : "acp") : "native");

  const targets = useMemo<Target[]>(
    () => [
      ...(agentList.data ?? [])
        .filter((a) => a.enabled)
        .map((a): Target => ({ id: `agent:${a.id}`, name: a.name, group: "external", target_agent_id: a.id, target_protocol: a.options.protocol === "codex_app_server" ? "codex_app_server" : "acp" })),
      ...(presetList.data ?? []).map((p): Target => ({ id: `preset:${p.id}`, name: p.name, group: "preset", target_preset_id: p.id, target_protocol: "native", model: p.model ?? undefined })),
      ...(providerList.data ?? [])
        .filter((p) => p.is_enabled)
        .map((p): Target => ({ id: `provider:${p.id}`, name: p.name, group: "provider", target_provider_id: p.id, target_protocol: "native", model: p.default_model })),
    ],
    [agentList.data, presetList.data, providerList.data],
  );
  const [chosen, setChosen] = useState<string | null>(null);
  const loaded = !agentList.loading && !presetList.loading && !providerList.loading;
  // Another protocol first: that is what a handoff is mostly for.
  const target = targets.find((x) => x.id === chosen) ?? (loaded ? (targets.find((x) => x.group === "external" && x.target_agent_id !== detail.acp?.agent_id) ?? targets[0]) : undefined);
  const agent = agentList.data?.find((a) => a.id === target?.target_agent_id);

  const [model, setModel] = useState<string | null>(null);
  const [effort, setEffort] = useState<ReasoningEffort>("default");
  const [config, setConfig] = useState<Record<string, string | boolean>>({});
  const [models, setModels] = useState<string[]>([]);
  const providerId = target?.target_provider_id;
  useEffect(() => {
    setModels([]);
    if (!providerId) return;
    let live = true;
    modelList(providerId)
      .then((m) => live && setModels(m))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [providerId]);
  const reasoning = useReasoning(useModelInfo(providerId, model ?? target?.model ?? ""), effort);
  const pick = (id: string) => {
    setChosen(id);
    setModel(null);
    setEffort("default");
    setConfig({});
  };

  const hasWorkspace = !!detail.lineage.workspace_root || !!detail.lineage.project_id;
  const [worktreeMode, setWorktreeMode] = useState<HandoffWorktreeMode>("takeover");
  const [carry, setCarry] = useState(true);
  const [policy, setPolicy] = useState<ApprovalPolicy>(detail.approval_policy);
  const [goal, setGoal] = useState(true);
  const [stopSource, setStopSource] = useState(true);
  const packetCacheKey = `handoff:${detail.id}:${detail.history.total_count}:${plan ? `${plan.call_id}:${JSON.stringify(plan.review)}` : ""}`;
  const packet = usePacket<HandoffPreview>(
    (mode, refresh) =>
      handoff.preview(detail.id, {
        target_protocol: target!.target_protocol,
        target_agent_id: target!.target_agent_id,
        target_preset_id: target!.target_preset_id,
        target_provider_id: target!.target_provider_id,
        mode,
        refresh,
        worktree_mode: worktreeMode,
        plan,
      }),
    (p) => p.packet_markdown,
    { cacheKey: packetCacheKey, canDistill: source === "native", ready: !!target },
  );
  const preview = packet.preview;
  const canFork = !placeOfSession(detail.lineage) && preview?.branch !== null;
  const mode = canFork ? worktreeMode : "takeover";
  const codex = target?.target_protocol === "codex_app_server";
  const withGoal = codex && goal;

  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const launch = async () => {
    if (!target || busy) return;
    setBusy(true);
    setError(null);
    try {
      const { session, goal_error } = await handoff.start(detail.id, {
        target_protocol: target.target_protocol,
        target_agent_id: target.target_agent_id,
        target_preset_id: target.target_preset_id,
        target_provider_id: target.target_provider_id,
        target_model: target.group === "provider" ? (model ?? undefined) : undefined,
        reasoning_effort: target.group === "provider" && effort !== "default" ? effort : undefined,
        acp_config: Object.keys(config).length > 0 ? config : undefined,
        approval_policy: target.group === "external" ? undefined : policy,
        worktree_mode: mode,
        carry_uncommitted: carry,
        start_goal: withGoal,
        stop_source_process: !!detail.acp?.connected && stopSource,
        packet_text: packet.text,
        plan: plan && { call_id: plan.call_id, review: plan.review },
      });
      if (goal_error) toast(t("handoff.goalError", { error: goal_error }), "error");
      else toast(t("handoff.started", { agent: target.name }));
      onDone();
      onClose();
      navigate("chat", session.id);
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
    }
  };

  const groups = { external: t("handoff.group.external"), preset: t("handoff.group.preset"), provider: t("handoff.group.provider") };
  const { model: agentModel, thinking } = splitAcpConfigOptions(agent?.probe?.config_options);
  const branch = preview?.branch ?? detail.lineage.worktree?.branch;
  return (
    <Modal
      size="lg"
      title={
        <span className="ho-title">
          {t("handoff.title")}
          {target && (
            <span className="plan-pill-s accent mono">
              {BACKEND[source]} → {BACKEND[target.target_protocol]}
            </span>
          )}
        </span>
      }
      subtitle={t("handoff.subtitle")}
      onClose={onClose}
    >
      {plan && <div className="ho-plan">{t("handoff.withPlan", { version: plan.version })}</div>}
      <div className="ho-grid">
        <div className="ho-field">
          <span className="ho-label">{t("handoff.target")}</span>
          <Select<string>
            value={target?.id ?? null}
            placeholder={t(loaded ? "handoff.targetPlaceholder" : "common.loading")}
            ariaLabel={t("handoff.target")}
            onChange={pick}
            align="stretch"
            options={targets.map((x) => ({ value: x.id, label: x.name, description: x.group === "external" ? `${groups.external} · ${BACKEND[x.target_protocol]}` : [groups[x.group], x.model].filter(Boolean).join(" · ") }))}
          />
        </div>
        <div className="ho-field">
          <span className="ho-label">{t("handoff.model")}</span>
          <div className="ho-pair">
            {target?.group === "provider" ? (
              <>
                <Select<string>
                  value={model ?? target.model ?? null}
                  ariaLabel={t("handoff.model")}
                  placeholder={t("handoff.modelDefault")}
                  onChange={setModel}
                  options={[...new Set([...(target.model ? [target.model] : []), ...models])].map((m) => ({ value: m, label: m }))}
                />
                <Select<ReasoningEffort> value={reasoning.value} ariaLabel={t("reasoning.label")} onChange={setEffort} options={reasoning.options.map((l) => ({ value: l.value, label: l.value === "default" ? t("handoff.effortDefault") : l.label }))} />
              </>
            ) : target?.group === "external" && (agentModel || thinking) ? (
              [agentModel, thinking].map(
                (o) =>
                  o && (
                    <Select<string>
                      key={o.id}
                      value={String(config[o.id] ?? (o === agentModel ? (agent?.options.default_model ?? o.current_value) : o.current_value))}
                      ariaLabel={o.name}
                      title={o.name}
                      onChange={(v) => setConfig((c) => ({ ...c, [o.id]: v }))}
                      options={o.options.map((c) => ({ value: c.value, label: c.name }))}
                    />
                  ),
              )
            ) : (
              <span className="ho-fixed">{target?.group === "preset" ? t("handoff.presetModel") : t("handoff.agentPolicy")}</span>
            )}
          </div>
        </div>
        {hasWorkspace && (
          <div className="ho-field">
            <span className="ho-label">
              {t("handoff.workspace")}
              {branch && <span className="ho-branch mono">{t("handoff.wt", { branch })}</span>}
            </span>
            <SegmentedControl<HandoffWorktreeMode>
              full
              ariaLabel={t("handoff.workspace")}
              value={mode}
              onChange={setWorktreeMode}
              options={[
                { value: "takeover", label: t("handoff.takeover") },
                { value: "fork_worktree", label: t("handoff.fork"), disabled: !canFork, title: canFork ? undefined : t("handoff.forkUnavailable") },
              ]}
            />
            <small className="ho-hint">{t(!canFork ? "handoff.forkUnavailable" : mode === "takeover" ? "handoff.takeoverHint" : "handoff.forkHint")}</small>
            {mode === "fork_worktree" && (preview?.dirty_files_count ?? 0) > 0 && <Checkbox checked={carry} onChange={setCarry} label={t("handoff.carry")} />}
          </div>
        )}
        <div className="ho-field">
          <span className="ho-label">{t("handoff.policy")}</span>
          {target?.group === "external" ? (
            <span className="ho-fixed">{t("handoff.agentPolicy")}</span>
          ) : (
            <Select<ApprovalPolicy> value={policy} ariaLabel={t("handoff.policy")} onChange={setPolicy} align="stretch" options={APPROVAL_POLICIES.map((p) => ({ value: p.value, label: t(p.label), description: t(p.hint) }))} />
          )}
          {codex && <Checkbox checked={goal} onChange={setGoal} label={t("handoff.goal")} />}
          {detail.acp?.connected && <Checkbox checked={stopSource} onChange={setStopSource} label={t("handoff.stopSource")} />}
        </div>
      </div>
      <PacketEditor
        title={t("handoff.packet")}
        packet={packet}
        pills={preview && preview.branch !== null && <span className="plan-pill-s mono" title={preview.workspace_summary}>{t("handoff.dirty", { count: preview.dirty_files_count })}</span>}
      />
      {error && (
        <p className="plan-error" role="alert">
          {error}
        </p>
      )}
      <div className="ho-foot">
        <span className="ho-safe">
          <LockIcon size={13} />
          {t("handoff.cacheSafe")}
        </span>
        <span className="spacer" />
        <button type="button" className="btn ghost" onClick={onClose}>
          {t("common.cancel")}
        </button>
        <button type="button" className="btn primary" disabled={!target || !preview || !packet.text.trim() || packet.distilling || busy} onClick={() => void launch()}>
          {busy ? <Spinner size={13} /> : <ArrowUpRightIcon size={13} />}
          {t(withGoal ? "handoff.launchGoal" : "handoff.launch", { agent: target?.name ?? "…" })}
        </button>
      </div>
    </Modal>
  );
}
