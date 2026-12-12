import { useMemo, useState } from "react";
import { errorText, presets, providers } from "../../api";
import { acp } from "../../api/acp";
import { missionControl, type CardProtocol, type DispatchRequest } from "../../api/missionControl";
import { projects } from "../../api/projects";
import { ssh } from "../../api/ssh";
import type { ApprovalPolicy } from "../../api/types";
import { Modal } from "../../components/common";
import { SegmentedControl, Switch } from "../../components/ui/controls";
import { Select } from "../../components/ui/Select";
import { useResource } from "../../hooks/useResource";
import { useT } from "../../i18n";

type Isolation = "local" | "worktree" | "ssh";
const NONE = "__none__";
const POLICIES: ApprovalPolicy[] = ["auto_readonly", "always_ask", "auto_all"];

/**
 * Dispatch Parallel Task: one step from "I want an agent on this" to a running session, with
 * its backend, isolation, policy and (for agents that track goals) a multi-turn goal.
 */
export function DispatchModal({
  initialProject,
  onClose,
  onDispatched,
}: {
  initialProject: string | null;
  onClose: () => void;
  onDispatched: (id: string, warning?: string) => void;
}) {
  const t = useT();
  const projectList = useResource(projects.list);
  const agentList = useResource(acp.list);
  const presetList = useResource(presets.list);
  const hostList = useResource(ssh.list);
  const providerList = useResource(providers.list);

  const [project, setProject] = useState<string>(initialProject ?? NONE);
  const [protocol, setProtocol] = useState<CardProtocol>("native");
  const [agentId, setAgentId] = useState<string | null>(null);
  const [presetId, setPresetId] = useState<string>(NONE);
  const [providerId, setProviderId] = useState<string | null>(null);
  // A worktree needs a project with a local Git root; start there only when one is picked.
  const [isolation, setIsolation] = useState<Isolation>(initialProject ? "worktree" : "local");
  const [baseRef, setBaseRef] = useState("");
  const [hostId, setHostId] = useState<string | null>(null);
  const [remotePath, setRemotePath] = useState("");
  const [policy, setPolicy] = useState<ApprovalPolicy>("auto_readonly");
  const [goal, setGoal] = useState(false);
  const [prompt, setPrompt] = useState("");
  const [title, setTitle] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const agents = useMemo(
    () => (agentList.data ?? []).filter((a) => a.enabled && (a.options.protocol ?? "acp") === protocol),
    [agentList.data, protocol],
  );
  const agent = agents.find((a) => a.id === agentId) ?? agents[0] ?? null;
  const selectedProject = (projectList.data ?? []).find((p) => p.id === project) ?? null;
  const enabledProviders = (providerList.data ?? []).filter((p) => p.is_enabled);
  const provider = enabledProviders.find((p) => p.id === providerId) ?? enabledProviders[0] ?? null;
  // Without a preset, a native session needs a provider unless the project names a default.
  const needsProvider =
    protocol === "native" && presetId === NONE && !selectedProject?.default_preset_id && !selectedProject?.default_provider_id;
  const localGitRoot = !!selectedProject?.roots.some((r) => !r.ssh_host_id);
  const goalCapable = protocol === "codex_app_server";
  const worktreeBlocked = isolation === "worktree" && !localGitRoot;
  const sshBlocked = isolation === "ssh" && (!hostId || !remotePath.trim());
  const agentMissing = protocol !== "native" && !agent;
  const canSubmit = !!prompt.trim() && !busy && !worktreeBlocked && !sshBlocked && !agentMissing && (!needsProvider || !!provider);

  const submit = async () => {
    if (!canSubmit) return;
    setBusy(true);
    setError(null);
    const req: DispatchRequest = {
      message: prompt.trim(),
      title: title.trim() || undefined,
      approval_policy: policy,
      project_id: isolation !== "ssh" && selectedProject ? selectedProject.id : undefined,
    };
    if (protocol === "native") {
      if (presetId !== NONE) req.preset_id = presetId;
      else if (needsProvider && provider) req.provider_id = provider.id;
    } else if (agent) {
      req.acp_agent_id = agent.id;
      if (goal && goalCapable) req.goal = prompt.trim();
    }
    if (isolation === "worktree") {
      req.isolation = "worktree";
      req.worktree_base_ref = baseRef.trim() || undefined;
    } else if (isolation === "ssh") {
      req.workspace_root = remotePath.trim();
      req.workspace_ssh_host_id = hostId;
    }
    try {
      const r = await missionControl.dispatch(req);
      onDispatched(r.session_id, r.goal_error ? t("mc.dispatch.goalFailed", { error: r.goal_error }) : undefined);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal title={t("mc.dispatch.title")} subtitle={t("mc.dispatch.subtitle")} onClose={onClose}>
      <form
        className="mc-dispatch"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <div className="grid2">
          <div className="field">
            <span className="field-label">{t("mc.dispatch.project")}</span>
            <Select<string>
              value={project}
              ariaLabel={t("mc.dispatch.project")}
              onChange={setProject}
              options={[
                { value: NONE, label: t("mc.dispatch.noProject") },
                ...(projectList.data ?? []).map((p) => ({ value: p.id, label: p.name })),
              ]}
            />
          </div>
          <div className="field">
            <span className="field-label">{t("mc.dispatch.backend")}</span>
            <SegmentedControl<CardProtocol>
              value={protocol}
              onChange={(p) => {
                setProtocol(p);
                setAgentId(null);
              }}
              full
              ariaLabel={t("mc.dispatch.backend")}
              options={[
                { value: "native", label: t("mc.protocol.native") },
                { value: "codex_app_server", label: t("mc.protocol.codex_app_server") },
                { value: "acp", label: t("mc.protocol.acp") },
              ]}
            />
          </div>
        </div>

        {protocol === "native" ? (
          <div className="field">
            <span className="field-label">{t("mc.dispatch.preset")}</span>
            <Select<string>
              value={presetId}
              ariaLabel={t("mc.dispatch.preset")}
              onChange={setPresetId}
              options={[
                { value: NONE, label: t("mc.dispatch.defaultPreset") },
                ...(presetList.data ?? []).map((p) => ({ value: p.id, label: p.name, description: p.model })),
              ]}
            />
            {needsProvider && (
              <Select<string>
                value={provider?.id}
                ariaLabel={t("mc.dispatch.provider")}
                placeholder={t("mc.dispatch.provider")}
                onChange={setProviderId}
                options={enabledProviders.map((p) => ({ value: p.id, label: p.name, description: p.default_model }))}
              />
            )}
          </div>
        ) : (
          <div className="field">
            <span className="field-label">{t("mc.dispatch.agent")}</span>
            {agents.length === 0 ? (
              <span className="field-error">{t("mc.dispatch.noAgents", { protocol: t(`mc.protocol.${protocol}`) })}</span>
            ) : (
              <Select<string>
                value={agent?.id}
                ariaLabel={t("mc.dispatch.agent")}
                onChange={setAgentId}
                options={agents.map((a) => ({ value: a.id, label: a.name }))}
              />
            )}
          </div>
        )}

        <div className="field">
          <span className="field-label">{t("mc.dispatch.isolation")}</span>
          <SegmentedControl<Isolation>
            value={isolation}
            onChange={setIsolation}
            full
            ariaLabel={t("mc.dispatch.isolation")}
            options={[
              { value: "local", label: t("mc.dispatch.local") },
              { value: "worktree", label: t("mc.dispatch.worktree") },
              { value: "ssh", label: t("mc.dispatch.ssh") },
            ]}
          />
          {isolation === "worktree" &&
            (worktreeBlocked ? (
              <span className="field-hint">{t("mc.dispatch.worktreeNeedsProject")}</span>
            ) : (
              <input
                className="mono"
                value={baseRef}
                aria-label={t("mc.dispatch.baseRef")}
                placeholder={`${t("mc.dispatch.baseRef")}: ${t("mc.dispatch.baseRefPlaceholder")}`}
                onChange={(e) => setBaseRef(e.target.value)}
              />
            ))}
          {isolation === "ssh" && (
            <div className="grid2">
              <Select<string>
                value={hostId}
                ariaLabel={t("mc.dispatch.sshHost")}
                placeholder={t("mc.dispatch.sshHost")}
                onChange={(id) => {
                  setHostId(id);
                  const h = (hostList.data ?? []).find((x) => x.id === id);
                  if (h?.default_path && !remotePath) setRemotePath(h.default_path);
                }}
                options={(hostList.data ?? []).map((h) => ({ value: h.id, label: h.name, description: h.host }))}
              />
              <input
                className="mono"
                value={remotePath}
                aria-label={t("mc.dispatch.remotePath")}
                placeholder={t("mc.dispatch.remotePath")}
                onChange={(e) => setRemotePath(e.target.value)}
              />
            </div>
          )}
        </div>

        <div className="grid2">
          <div className="field">
            <span className="field-label">{t("mc.dispatch.policy")}</span>
            <Select<ApprovalPolicy>
              value={policy}
              ariaLabel={t("mc.dispatch.policy")}
              onChange={setPolicy}
              options={POLICIES.map((p) => ({ value: p, label: t(`mc.policy.${p}`) }))}
            />
          </div>
          {goalCapable && (
            <div className="field">
              <span className="field-label">{t("mc.dispatch.goal")}</span>
              <Switch checked={goal} onChange={setGoal} label={t("mc.dispatch.goalHint")} />
            </div>
          )}
        </div>

        <div className="field">
          <span className="field-label">{t("mc.dispatch.prompt")}</span>
          <textarea rows={5} value={prompt} placeholder={t("mc.dispatch.promptPlaceholder")} onChange={(e) => setPrompt(e.target.value)} />
        </div>
        <div className="field">
          <span className="field-label">{t("mc.dispatch.titleLabel")}</span>
          <input value={title} onChange={(e) => setTitle(e.target.value)} />
        </div>

        {error && <p className="field-error">{error}</p>}
        <div className="modal-foot">
          <button type="button" className="ghost" onClick={onClose}>
            {t("mc.dispatch.cancel")}
          </button>
          <button type="submit" className="primary" disabled={!canSubmit}>
            {busy ? t("mc.dispatch.submitting") : t("mc.dispatch.submit")}
          </button>
        </div>
      </form>
    </Modal>
  );
}
