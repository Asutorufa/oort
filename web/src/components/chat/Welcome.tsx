import { motion } from "motion/react";
import { useEffect, useState } from "react";
import { acp, ACP_AGENTS_CHANGED, errorText, mcpServers, presets, projects, PROJECTS_CHANGED, providers, sessions, skills, ssh } from "../../api";
import { sshUri } from "../../api/ssh";
import { VISUALS, type CreateSessionRequest, type Project, type Visuals } from "../../api/types";
import { FolderOpenIcon, MenuIcon, ServerIcon } from "../../brand/Icons";
import { OortMark } from "../../brand/OortMark";
import { navigate } from "../../hooks/useHashRoute";
import { useOnReturn } from "../../hooks/useOnReturn";
import { useResource } from "../../hooks/useResource";
import { useT } from "../../i18n";
import { NEW_DRAFT } from "../../lib/drafts";
import { clearModelLists } from "../../lib/modelList";
import { fadeSlow } from "../../lib/motion";
import { ErrorBar } from "../common";
import { Select } from "../ui";
import { WorkspacePathPicker } from "../workspace/WorkspacePathPicker";
import { useRepoProbe, WorktreeComposerPill, WorktreeIsolationCard, type IsolationTarget } from "../workspace/WorktreeIsolationCard";
import { Composer } from "./Composer";
import { ModelPicker } from "./ModelPicker";
import { ToolsMenu } from "./ToolsMenu";

type WorkspaceMode = "project" | "single" | "none";

/** The new-chat screen: pick a project, single folder, or preset and start typing. */
export function Welcome({
  visible,
  onCreated,
  onOpenMenu,
}: {
  visible: boolean;
  onCreated: (id: string) => void;
  onOpenMenu?: () => void;
}) {
  const projectList = useResource(projects.list);
  const presetList = useResource(presets.list);
  const providerList = useResource(providers.list);
  const serverList = useResource(mcpServers.list);
  const skillList = useResource(skills.list);
  const agentList = useResource(acp.list);
  /** An external ACP agent (#118) to run the chat on instead of a native model. */
  const [acpAgentId, setAcpAgentId] = useState<string | null>(() => localStorage.getItem("oort.acpAgentId") || null);
  const [presetId, setPresetId] = useState<string | null>(null);
  const [projectId, setProjectId] = useState<string | null>(() => localStorage.getItem("oort.projectId") || null);
  const [wsMode, setWsMode] = useState<WorkspaceMode>(() => {
    const saved = localStorage.getItem("oort.projectId");
    return saved ? "project" : "none";
  });
  const t = useT();
  const [providerId, setProviderId] = useState<string>("");
  const [model, setModel] = useState("");
  const [skillIds, setSkillIds] = useState<string[]>([]);
  const [serverIds, setServerIds] = useState<string[]>([]);
  const [groups, setGroups] = useState<string[]>(() =>
    JSON.parse(localStorage.getItem("oort.groups") ?? '["core_ux","memory","utilities"]'),
  );
  const [workspace, setWorkspace] = useState(() => localStorage.getItem("oort.workspace") ?? "");
  /** The single folder is on this SSH host (#100); "" for this machine. */
  const [wsHost, setWsHost] = useState(() => localStorage.getItem("oort.workspaceHost") ?? "");
  const hostList = useResource(ssh.list);
  const hosts = hostList.data ?? [];
  const hostName = (id?: string | null) => hosts.find((h) => h.id === id)?.name ?? "?";
  // A host that was removed falls back to this machine.
  const remoteHost = wsHost && hosts.some((h) => h.id === wsHost) ? wsHost : "";
  const [visuals, setVisuals] = useState<Visuals>(() => VISUALS.find((v) => v === localStorage.getItem("oort.visuals")) ?? "auto");
  /** Git worktree isolation (#106), remembered across new chats. */
  const [isolate, setIsolate] = useState(() => localStorage.getItem("oort.isolateWorktree") === "1");
  const [baseRef, setBaseRef] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [startingLabel, setStartingLabel] = useState<string | null>(null);

  useOnReturn(visible, () => {
    projectList.reload();
    presetList.reload();
    providerList.reload();
    serverList.reload();
    skillList.reload();
    agentList.reload();
    clearModelLists();
  });

  const reloadAgents = agentList.reload;
  useEffect(() => {
    const onChanged = () => reloadAgents();
    window.addEventListener(ACP_AGENTS_CHANGED, onChanged);
    return () => window.removeEventListener(ACP_AGENTS_CHANGED, onChanged);
  }, [reloadAgents]);

  const reloadProjects = projectList.reload;
  useEffect(() => {
    const onChanged = () => reloadProjects();
    window.addEventListener(PROJECTS_CHANGED, onChanged);
    return () => window.removeEventListener(PROJECTS_CHANGED, onChanged);
  }, [reloadProjects]);

  // A preset or project deleted in settings is no longer selected.
  useEffect(() => {
    if (presetId && presetList.data && !presetList.data.some((p) => p.id === presetId)) setPresetId(null);
  }, [presetId, presetList.data]);

  useEffect(() => {
    if (projectId && projectList.data && !projectList.data.some((p) => p.id === projectId)) {
      setProjectId(null);
      localStorage.removeItem("oort.projectId");
      if (wsMode === "project") setWsMode("none");
    }
  }, [projectId, projectList.data, wsMode]);

  const allProjects = projectList.data ?? [];
  const selectedProject: Project | null =
    wsMode === "project" && projectId ? (allProjects.find((p) => p.id === projectId) ?? null) : null;
  const projectPresetName = selectedProject?.default_preset_id
    ? presetList.data?.find((p) => p.id === selectedProject.default_preset_id)?.name
    : null;

  const selectProject = (id: string) => {
    setProjectId(id);
    setWsMode("project");
    localStorage.setItem("oort.projectId", id);
  };

  const selectSingleFolder = () => {
    setProjectId(null);
    setWsMode("single");
    localStorage.removeItem("oort.projectId");
    if (!groups.includes("workspace")) setGroups([...groups, "workspace"]);
  };

  const selectNoWorkspace = () => {
    setProjectId(null);
    setWsMode("none");
    localStorage.removeItem("oort.projectId");
    if (groups.includes("workspace")) setGroups(groups.filter((g) => g !== "workspace"));
  };

  const handleGroupsChange = (next: string[]) => {
    setGroups(next);
    if (!selectedProject) {
      const hasWs = next.includes("workspace");
      if (hasWs && wsMode === "none") setWsMode("single");
      else if (!hasWs && wsMode === "single") setWsMode("none");
    }
  };

  // The folder a worktree would isolate: the single folder, or the Project's primary local root.
  const isolationTarget: IsolationTarget | null = (() => {
    if (selectedProject) {
      const local = selectedProject.roots.filter((r) => !r.ssh_host_id && !r.read_only);
      const root = local.find((r) => r.is_primary) ?? local[0];
      return root ? { path: root.path, alias: root.alias, remote: false } : null;
    }
    if (wsMode === "single" && workspace.trim()) return { path: workspace.trim(), alias: "", remote: !!remoteHost };
    return null;
  })();
  const probe = useRepoProbe(isolationTarget?.path ?? null, isolationTarget?.remote ?? false);
  const isolating = !!isolationTarget && !isolationTarget.remote && !!probe?.is_git_repo && probe.is_toplevel && isolate;
  // A base branch picked for another repository does not carry over.
  useEffect(() => setBaseRef(""), [probe?.repo?.toplevel]);
  const isolation = isolating
    ? {
        isolation: "worktree" as const,
        worktree_base_ref: baseRef || undefined,
        worktree_root: isolationTarget?.alias || undefined,
      }
    : {};
  const setIsolateRemembered = (v: boolean) => {
    setIsolate(v);
    localStorage.setItem("oort.isolateWorktree", v ? "1" : "0");
  };

  const enabled = (providerList.data ?? []).filter((p) => p.is_enabled);
  const provider = enabled.find((p) => p.id === providerId) ?? enabled[0];

  const acpAgent = (agentList.data ?? []).find((a) => a.enabled && a.id === acpAgentId) ?? null;
  const pickAcpAgent = (id: string | null) => {
    setAcpAgentId(id);
    if (id) localStorage.setItem("oort.acpAgentId", id);
    else localStorage.removeItem("oort.acpAgentId");
  };

  const start = async (message: string, attachment_ids: string[]) => {
    setError(null);
    if (acpAgent) {
      const folder = wsMode === "single" && workspace.trim() ? workspace.trim() : undefined;
      localStorage.setItem("oort.workspace", workspace);
      setStartingLabel(isolating ? t("welcome.startingWorktree") : t("welcome.startingAcp", { name: acpAgent.name }));
      try {
        const d = await sessions.create({
          acp_agent_id: acpAgent.id,
          project_id: selectedProject?.id,
          workspace_root: selectedProject ? undefined : folder,
          workspace_ssh_host_id: !selectedProject && folder && remoteHost ? remoteHost : undefined,
          ...isolation,
          message,
          attachment_ids,
        });
        onCreated(d.id);
      } catch (e) {
        setError(errorText(e));
        throw e;
      } finally {
        setStartingLabel(null);
      }
      return;
    }
    const activeGroups =
      wsMode === "single" && workspace.trim() && !groups.includes("workspace")
        ? [...groups, "workspace"]
        : wsMode === "none"
          ? groups.filter((g) => g !== "workspace")
          : groups;

    const req: CreateSessionRequest = selectedProject
      ? {
          project_id: selectedProject.id,
          preset_id: presetId ?? undefined,
          provider_id: !presetId && !selectedProject.default_preset_id && !selectedProject.default_provider_id ? provider?.id : undefined,
          model: !presetId ? model.trim() || undefined : undefined,
          skill_ids: !presetId && skillIds.length > 0 ? skillIds : undefined,
          mcp_server_ids: !presetId && serverIds.length > 0 ? serverIds : undefined,
          builtin_groups: !presetId ? activeGroups : undefined,
          visuals: !presetId ? visuals : undefined,
          ...isolation,
          message,
          attachment_ids,
        }
      : presetId
        ? { preset_id: presetId, message, attachment_ids }
        : {
            provider_id: provider?.id,
            model: model.trim() || undefined,
            skill_ids: skillIds,
            mcp_server_ids: serverIds,
            builtin_groups: activeGroups,
            workspace_root: activeGroups.includes("workspace") ? workspace.trim() : undefined,
            workspace_ssh_host_id: activeGroups.includes("workspace") && remoteHost ? remoteHost : undefined,
            visuals,
            ...isolation,
            message,
            attachment_ids,
          };
    localStorage.setItem("oort.groups", JSON.stringify(groups));
    localStorage.setItem("oort.workspace", workspace);
    localStorage.setItem("oort.workspaceHost", remoteHost);
    localStorage.setItem("oort.visuals", visuals);
    const mcpIds = req.mcp_server_ids ?? [];
    const mcpNames = mcpIds
      .map((mid) => serverList.data?.find((s) => s.id === mid)?.name)
      .filter((n): n is string => Boolean(n));
    setStartingLabel(
      isolating
        ? t("welcome.startingWorktree")
        : mcpNames.length > 0
          ? t("welcome.startingMcpNamed", { names: mcpNames.join(", ") })
          : mcpIds.length > 0
            ? t("welcome.startingMcp", { count: mcpIds.length })
            : t("welcome.startingSession"),
    );
    try {
      const d = await sessions.create(req);
      onCreated(d.id);
    } catch (e) {
      setError(errorText(e));
      throw e;
    } finally {
      setStartingLabel(null);
    }
  };

  const placeholder = (() => {
    if (isolating) return t("wt.composerPlaceholder");
    if (!selectedProject) return t("composer.placeholderNew");
    const aliases = selectedProject.roots
      .slice(0, 2)
      .map((r) => `@${r.alias}/`)
      .join(" / ");
    if (aliases) {
      return t("projects.composerPlaceholder", { name: selectedProject.name, hint: aliases });
    }
    return t("projects.composerPlaceholderSimple", { name: selectedProject.name });
  })();

  const projectMetaSummary = [
    projectPresetName ? t("projects.presetLabel", { name: projectPresetName }) : null,
    selectedProject?.instructions ? t("projects.instructionsActive") : null,
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <motion.div className="welcome" initial={{ opacity: 0 }} animate={{ opacity: 1 }} transition={fadeSlow}>
      {/* Keeps the 48px top line continuous with the sidebar header and exposes the mobile menu trigger. */}
      <header className="chat-top">
        <div className="chat-top-left">
          {onOpenMenu && (
            <button
              type="button"
              className="insp-icon mobile-menu-btn"
              onClick={onOpenMenu}
              aria-label={t("sidebar.openMenu")}
              title={t("sidebar.openMenu")}
            >
              <MenuIcon size={17} />
            </button>
          )}
        </div>
      </header>
      <div className="welcome-inner">
        <OortMark size={36} />
        <h1>{t("welcome.title")}</h1>

        {/* Project Picker + Quick Single Folder Selector (#62) */}
        <div className="welcome-projects">
          <div className="welcome-proj-bar">
            <div className="welcome-proj-pills">
              {allProjects.map((p) => {
                const active = selectedProject?.id === p.id;
                return (
                  <button
                    key={p.id}
                    type="button"
                    className={`welcome-proj-pill ${active ? "active" : ""}`}
                    onClick={() => selectProject(p.id)}
                  >
                    {active && <span className="welcome-proj-dot" />}
                    <span>
                      {p.name}
                      {active && p.roots.length > 0
                        ? ` (${t("projects.rootCount", { count: p.roots.length })})`
                        : ""}
                    </span>
                  </button>
                );
              })}
              <button
                type="button"
                className={`welcome-proj-pill ${wsMode === "single" ? "active" : ""}`}
                onClick={selectSingleFolder}
              >
                <FolderOpenIcon size={13} />
                <span>{t("projects.pickerSingleFolder")}</span>
              </button>
              <button
                type="button"
                className={`welcome-proj-pill muted ${wsMode === "none" ? "active" : ""}`}
                onClick={selectNoWorkspace}
              >
                <span>{t("projects.pickerNoWorkspace")}</span>
              </button>
            </div>
            <button
              type="button"
              className="welcome-proj-manage"
              onClick={() => navigate("projects")}
            >
              {t("projects.manage")}
            </button>
          </div>

          {selectedProject && selectedProject.roots.length > 0 && (
            <div className="welcome-roots-card">
              <div className="welcome-roots-head">
                <span className="welcome-roots-title">{t("projects.attachedRoots")}</span>
                {projectMetaSummary && <span className="welcome-roots-meta">{projectMetaSummary}</span>}
              </div>
              <div className="welcome-roots-grid">
                {selectedProject.roots.map((r) => (
                  <div key={r.id} className="welcome-root-tile">
                    <div className="welcome-root-info">
                      <div className="welcome-root-alias">@{r.alias}</div>
                      <div className="welcome-root-path" title={r.ssh_host_id ? sshUri(hostName(r.ssh_host_id), r.path) : r.path}>
                        {r.ssh_host_id ? sshUri(hostName(r.ssh_host_id), r.path) : r.path}
                      </div>
                    </div>
                    {r.is_primary ? (
                      <span className="proj-badge primary">{t("projects.rootPrimary")}</span>
                    ) : r.read_only ? (
                      <span className="proj-badge ro">{t("projects.rootReadOnly")}</span>
                    ) : (
                      <span className="proj-badge rw">{t("projects.rootRwShort")}</span>
                    )}
                  </div>
                ))}
              </div>
            </div>
          )}

          {wsMode === "single" && (
            <div className="welcome-roots-card welcome-single">
              {hosts.length > 0 && (
                <Select
                  className="welcome-host-select"
                  ariaLabel={t("ssh.root.location")}
                  icon={<ServerIcon size={13} />}
                  value={remoteHost}
                  onChange={(v) => {
                    setWsHost(v);
                    const def = hosts.find((h) => h.id === v)?.default_path;
                    // The saved folder is only reused on the machine it belongs to.
                    const saved = (localStorage.getItem("oort.workspaceHost") ?? "") === v ? localStorage.getItem("oort.workspace") : null;
                    setWorkspace(saved ?? (v ? (def ?? "") : ""));
                  }}
                  options={[
                    { value: "", label: t("ssh.workspace.local") },
                    ...hosts.map((h) => ({ value: h.id, label: t("ssh.root.badge", { host: h.name }), description: h.host })),
                  ]}
                />
              )}
              <WorkspacePathPicker
                key={remoteHost || "local"}
                sshHostId={remoteHost || null}
                sshHostName={remoteHost ? hostName(remoteHost) : undefined}
                value={workspace}
                onChange={setWorkspace}
                placeholder={t("projects.rootPathPlaceholder")}
                ariaLabel={t("projects.pickerSingleFolder")}
              />
            </div>
          )}
          {isolationTarget && (
            <WorktreeIsolationCard
              target={isolationTarget}
              probe={probe}
              enabled={isolate}
              onEnabled={setIsolateRemembered}
              baseRef={baseRef}
              onBaseRef={setBaseRef}
            />
          )}
        </div>

        {(presetList.data ?? []).length > 0 && (
          <div className="preset-row">
            {(presetList.data ?? []).map((p) => (
              <button
                key={p.id}
                className={`preset-chip ${presetId === p.id ? "on" : ""}`}
                onClick={() => setPresetId(presetId === p.id ? null : p.id)}
                title={p.description}
              >
                {p.name}
              </button>
            ))}
          </div>
        )}
        {startingLabel && (
          <div className="thread-waiting welcome-waiting" role="status" aria-live="polite">
            <span className="thread-waiting-dot" aria-hidden="true" />
            <span>{startingLabel}</span>
          </div>
        )}
        <ErrorBar error={error} onDismiss={() => setError(null)} />
      </div>
      <Composer
        draftKey={NEW_DRAFT}
        busy={false}
        commands={[]}
        onSend={(text, _skills, ids) => start(text, ids)}
        autoFocus
        placeholder={placeholder}
        // A preset fixes the model and tools, so neither control is offered with one.
        toolsSlot={
          <>
          {!presetId && (
            <ToolsMenu
              groups={groups}
              onGroups={handleGroupsChange}
              workspaceRoot={workspace}
              onWorkspaceRoot={setWorkspace}
              hideWorkspace={Boolean(selectedProject)}
              skills={skillList.data ?? []}
              skillIds={skillIds}
              onSkillIds={setSkillIds}
              servers={(serverList.data ?? []).filter((s) => s.is_enabled)}
              serverIds={serverIds}
              onServerIds={setServerIds}
              visuals={visuals}
              onVisuals={setVisuals}
            />
          )}
          {isolating && <WorktreeComposerPill label={t("wt.composerPill", { branch: "oort/session-…" })} />}
          </>
        }
        modelSlot={
          !presetId && (
            <ModelPicker
              providers={enabled}
              provider={provider}
              model={model}
              onProvider={setProviderId}
              onModel={setModel}
              acpAgents={agentList.data ?? []}
              acpAgentId={acpAgent?.id ?? null}
              onAcpAgent={pickAcpAgent}
            />
          )
        }
      />
    </motion.div>
  );
}
