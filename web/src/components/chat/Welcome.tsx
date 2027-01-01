import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useEffect, useMemo, useRef, useState } from "react";
import { acp, ACP_AGENTS_CHANGED, errorText, mcpServers, presets, projects, PROJECTS_CHANGED, providers, sessions, skills } from "../../api";
import type { CreateSessionRequest, Project, ReasoningEffort, SessionMode, Visuals } from "../../api/types";
import { EyeOffIcon, FolderOpenIcon, MenuIcon, ServerIcon, SettingsIcon } from "../../brand/Icons";
import { OortMark } from "../../brand/OortMark";
import { navigate } from "../../hooks/useHashRoute";
import { useOnReturn } from "../../hooks/useOnReturn";
import { machineHint, machineLabel, useMachines } from "../../hooks/useMachines";
import { useResource } from "../../hooks/useResource";
import { useT } from "../../i18n";
import { currentWorkspace, loadChatDefaults, reconcileChatDefaults, saveChatDefaults, type ChatDefaults, type WorkspaceMode } from "../../lib/chatDefaults";
import { NEW_DRAFT } from "../../lib/drafts";
import { nodePlace, placeOfRoot, sessionPlace, type Place } from "../../lib/place";
import { NEW_PRIVATE_DRAFT } from "../../lib/privateChat";
import { forgetModelInfo } from "../../hooks/useModelInfo";
import { clearModelLists } from "../../lib/modelList";
import { fade, fadeSlow } from "../../lib/motion";
import { paneSliding } from "../../lib/paneSlide";
import { ErrorBar } from "../common";
import { Select } from "../ui";
import { WorkspacePathPicker } from "../workspace/WorkspacePathPicker";
import { useRepoProbe, WorktreeComposerPill, WorktreeIsolationCard, type IsolationTarget } from "../workspace/WorktreeIsolationCard";
import { Composer } from "./Composer";
import { ModelPicker } from "./ModelPicker";
import { PresetIcon, presetPage, PresetSetting } from "./PresetSelect";
import { countTools, ToolsSettings, type ToolsProps } from "./ToolsMenu";
import { BotSelect } from "../everyday/BotSelect";
import { EverydayHeaderControls } from "../everyday/ModeSwitch";
import { botName, DESIGN_BOT, sortBots, START_WITH_BOT, takeSkipAutoBot } from "../../lib/bots";
import { AccentScope } from "../../theme/ThemeProvider";
import { BotAvatar } from "../everyday/BotAvatar";
import { BotFigure, hasPack } from "../everyday/BotFigure";
import { useSimplified, useUiMode } from "../../lib/uiMode";
import { useBotOverride } from "./useBotOverride";

/** The new-chat screen: pick a project, single folder, or preset and start typing. */
export function Welcome({
  visible,
  isPrivate = false,
  onCreated,
  onOpenMenu,
}: {
  visible: boolean;
  /** Starts a private chat (#278): no external agent, no worktree, and no choice is remembered. */
  isPrivate?: boolean;
  onCreated: (id: string) => void;
  onOpenMenu?: () => void;
}) {
  const projectList = useResource(projects.list);
  const presetList = useResource(presets.list);
  const providerList = useResource(providers.list);
  const serverList = useResource(mcpServers.list);
  const skillList = useResource(skills.list);
  const agentList = useResource(acp.list);
  // Every choice below starts from the last-used new-chat settings (#150).
  const [saved] = useState(loadChatDefaults);
  /** An external ACP agent (#118) to run the chat on instead of a native model. */
  const [acpAgentId, setAcpAgentId] = useState<string | null>(saved.acpAgentId);
  const [acpConfig, setAcpConfig] = useState<Record<string, Record<string, string | boolean>>>(saved.acpConfig);
  const [presetId, setPresetId] = useState<string | null>(saved.presetId);
  const [projectId, setProjectId] = useState<string | null>(saved.projectId);
  const [wsMode, setWsMode] = useState<WorkspaceMode>(saved.wsMode === "project" && !saved.projectId ? "none" : saved.wsMode);
  const t = useT();
  const [providerId, setProviderId] = useState<string>(saved.providerId);
  const [model, setModel] = useState(saved.model);
  const [reasoningEffort, setReasoningEffort] = useState<ReasoningEffort>(saved.reasoningEffort);
  const [skillIds, setSkillIds] = useState<string[]>(saved.skillIds);
  const [serverIds, setServerIds] = useState<string[]>(saved.serverIds);
  const [groups, setGroups] = useState<string[]>(saved.groups);
  const [workspace, setWorkspace] = useState(() => currentWorkspace(saved));
  /** The machine the single folder is on (#100, #322); "" for this one. */
  const [wsHost, setWsHost] = useState(saved.workspaceHost);
  /** The last folder used on each host, so switching hosts restores it. */
  const workspacesRef = useRef(saved.workspaces);
  const { machines, find: machineAt, uri: machineUri } = useMachines();
  // A host that was removed falls back to this machine.
  const remoteHost = machineAt(wsHost)?.place ?? "";
  const [visuals, setVisuals] = useState<Visuals>(saved.visuals);
  /** Git worktree isolation (#106), remembered across new chats. */
  const [isolate, setIsolate] = useState(saved.isolateWorktree);
  const [baseRef, setBaseRef] = useState("");
  /** Plan or Act (#201); `null` follows the preset. Never remembered: a chat starts in Act. */
  const [mode, setMode] = useState<SessionMode | null>(null);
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
    forgetModelInfo();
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

  const current: ChatDefaults = {
    providerId,
    model,
    reasoningEffort,
    acpAgentId,
    acpConfig,
    presetId,
    groups,
    serverIds,
    skillIds,
    visuals,
    wsMode,
    projectId,
    workspaceHost: wsHost,
    workspaces: { ...workspacesRef.current, [wsHost]: workspace },
    isolateWorktree: isolate,
  };

  // Remember every change, so the next new chat (or a reload) starts from it.
  const serialized = JSON.stringify(current);
  useEffect(() => {
    const d = JSON.parse(serialized) as ChatDefaults;
    workspacesRef.current = d.workspaces;
    if (!isPrivate) saveChatDefaults(d);
  }, [serialized, isPrivate]);

  // Whatever was deleted or disabled in settings since is no longer selected.
  const reconciled = reconcileChatDefaults(current, {
    providers: providerList.data,
    servers: serverList.data,
    skills: skillList.data,
    projects: projectList.data,
    presets: presetList.data,
    agents: agentList.data,
  });
  const stale = reconciled === current ? null : JSON.stringify(reconciled);
  useEffect(() => {
    if (!stale) return;
    const r = JSON.parse(stale) as ChatDefaults;
    setProviderId(r.providerId);
    setModel(r.model);
    setAcpAgentId(r.acpAgentId);
    setPresetId(r.presetId);
    setProjectId(r.projectId);
    setWsMode(r.wsMode);
    setServerIds(r.serverIds);
    setSkillIds(r.skillIds);
  }, [stale]);

  const allProjects = projectList.data ?? [];
  // Everyday Mode (#255): no folders or projects, a bot instead of a model.
  const simplified = useSimplified();
  const { advanced } = useUiMode();
  const bots = useMemo(() => sortBots(presetList.data ?? []), [presetList.data]);
  const autoBot = useRef(false);
  useEffect(() => {
    if (!simplified || autoBot.current) return;
    // "Design a bot in chat" starts without one; an already-chosen bot also settles auto-picking.
    if (takeSkipAutoBot() || presetId) {
      autoBot.current = true;
      return;
    }
    if (!bots[0]) return;
    autoBot.current = true;
    setPresetId(bots[0].id);
  }, [simplified, bots, presetId]);
  useEffect(() => {
    const pick = (e: Event) => {
      autoBot.current = true;
      setPresetId((e as CustomEvent<string>).detail);
    };
    // Already on the new-chat screen: drop the bot and add `self_config` for save_bot.
    const design = () => {
      takeSkipAutoBot();
      autoBot.current = true;
      setPresetId(null);
      setGroups((g) => (g.includes("self_config") ? g : [...g, "self_config"]));
    };
    window.addEventListener(START_WITH_BOT, pick);
    window.addEventListener(DESIGN_BOT, design);
    return () => {
      window.removeEventListener(START_WITH_BOT, pick);
      window.removeEventListener(DESIGN_BOT, design);
    };
  }, []);
  const effWsMode: WorkspaceMode = simplified ? "none" : wsMode;
  const selectedProject: Project | null =
    effWsMode === "project" && projectId ? (allProjects.find((p) => p.id === projectId) ?? null) : null;
  const projectPresetName = selectedProject?.default_preset_id
    ? presetList.data?.find((p) => p.id === selectedProject.default_preset_id)?.name
    : null;

  /** A preset runs on its own provider, so it takes the place of an external agent. */
  const pickPreset = (id: string | null) => {
    setPresetId(id);
    if (id) setAcpAgentId(null);
  };

  const selectProject = (id: string) => {
    setProjectId(id);
    setWsMode("project");
  };

  const selectSingleFolder = () => {
    setProjectId(null);
    setWsMode("single");
    if (!groups.includes("workspace")) setGroups([...groups, "workspace"]);
  };

  const selectNoWorkspace = () => {
    setProjectId(null);
    setWsMode("none");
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
    if (isPrivate) return null;
    if (selectedProject) {
      const local = selectedProject.roots.filter((r) => !placeOfRoot(r) && !r.read_only);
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

  const enabled = (providerList.data ?? []).filter((p) => p.is_enabled);
  const provider = enabled.find((p) => p.id === providerId) ?? enabled[0];

  // An agent picked earlier in Workbench stays out of Everyday unless its picker is in view:
  // a bot starts the chat, and without Advanced the model picker is hidden.
  const acpAgent = isPrivate || (simplified && (presetId || !advanced)) ? null : ((agentList.data ?? []).find((a) => a.enabled && a.id === acpAgentId) ?? null);
  /** An agent on a remote node (#322) only works in folders there. */
  const agentPlace = acpAgent?.transport.type === "node" ? nodePlace(acpAgent.transport.remote_node_id) : "";
  const pickPlace = (v: Place) => {
    setWsHost(v);
    // Each machine keeps its own last folder.
    setWorkspace(workspacesRef.current[v] ?? machineAt(v)?.default_path ?? "");
  };
  const placeToPick = agentPlace && agentPlace !== wsHost && machineAt(agentPlace) ? agentPlace : null;
  useEffect(() => {
    if (placeToPick) pickPlace(placeToPick);
  }, [placeToPick]); // eslint-disable-line react-hooks/exhaustive-deps
  // A picked preset's model and thinking can be overridden for this chat (in Everyday, with Advanced).
  const botOverride = useBotOverride(!acpAgent && presetId ? presetList.data?.find((p) => p.id === presetId) : undefined, enabled);
  const override = botOverride.active ? botOverride.request : {};
  /** The preset the chat starts with: an external agent runs without one. */
  const activePreset = acpAgent ? null : presetId;
  const pickedPreset = activePreset ? presetList.data?.find((p) => p.id === activePreset) : undefined;
  const pickedBot = pickedPreset?.is_bot ? pickedPreset : undefined;
  const presetChoice = { presets: presetList.data ?? [], value: activePreset, projectDefault: projectPresetName };
  const showPresets = !simplified && (presetList.data ?? []).length > 0;
  // A preset fixes the tools, and an external agent brings its own.
  const showTools = !acpAgent && !presetId;

  const setAcpOption = (id: string, value: string | boolean) => {
    if (!acpAgent) return;
    setAcpConfig((prev) => ({
      ...prev,
      [acpAgent.id]: { ...prev[acpAgent.id], [id]: value },
    }));
  };

  const start = async (message: string, attachment_ids: string[], mentioned_files?: string[]) => {
    setError(null);
    const mentions = mentioned_files?.length ? mentioned_files : undefined;
    if (acpAgent) {
      const folder = wsMode === "single" && workspace.trim() ? workspace.trim() : undefined;
      const rawCfg = acpConfig[acpAgent.id] ?? {};
      const probedOpts = acpAgent.probe?.config_options ?? [];
      const initialAcpConfig: Record<string, string | boolean> = {};
      for (const [cid, val] of Object.entries(rawCfg)) {
        const opt = probedOpts.find((o) => o.id === cid);
        if (!opt) continue;
        if (opt.type === "select" && typeof val === "string" && opt.options.some((c) => c.value === val)) {
          initialAcpConfig[cid] = val;
        } else if (opt.type === "boolean" && typeof val === "boolean") {
          initialAcpConfig[cid] = val;
        }
      }
      setStartingLabel(isolating ? t("welcome.startingWorktree") : t("welcome.startingAcp", { name: acpAgent.name }));
      try {
        const d = await sessions.create({
          acp_agent_id: acpAgent.id,
          acp_config: Object.keys(initialAcpConfig).length > 0 ? initialAcpConfig : undefined,
          project_id: selectedProject?.id,
          workspace_root: selectedProject ? undefined : folder,
          ...sessionPlace(!selectedProject && folder ? remoteHost : ""),
          ...isolation,
          message,
          attachment_ids,
          mentioned_files: mentions,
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
      effWsMode === "single" && workspace.trim() && !groups.includes("workspace")
        ? [...groups, "workspace"]
        : effWsMode === "none"
          ? groups.filter((g) => g !== "workspace")
          : groups;

    const effort = reasoningEffort !== "default" ? reasoningEffort : undefined;
    const req: CreateSessionRequest = selectedProject
      ? {
          project_id: selectedProject.id,
          preset_id: presetId ?? undefined,
          ...(presetId ? override : {}),
          provider_id: !presetId && !selectedProject.default_preset_id && !selectedProject.default_provider_id ? provider?.id : undefined,
          model: !presetId ? model.trim() || undefined : undefined,
          reasoning_effort: !presetId ? effort : undefined,
          skill_ids: !presetId && skillIds.length > 0 ? skillIds : undefined,
          mcp_server_ids: !presetId && serverIds.length > 0 ? serverIds : undefined,
          builtin_groups: !presetId ? activeGroups : undefined,
          visuals: !presetId ? visuals : undefined,
          ...isolation,
          message,
          attachment_ids,
          mentioned_files: mentions,
        }
      : presetId
        ? { preset_id: presetId, ...override, message, attachment_ids, mentioned_files: mentions }
        : {
            provider_id: provider?.id,
            model: model.trim() || undefined,
            reasoning_effort: effort,
            skill_ids: skillIds,
            mcp_server_ids: serverIds,
            builtin_groups: activeGroups,
            workspace_root: activeGroups.includes("workspace") ? workspace.trim() : undefined,
            ...sessionPlace(activeGroups.includes("workspace") ? remoteHost : ""),
            visuals,
            ...isolation,
            message,
            attachment_ids,
            mentioned_files: mentions,
          };
    if (mode) req.session_mode = mode;
    if (isPrivate) req.ephemeral = true;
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

  const modePreset = presetList.data?.find((p) => p.id === (presetId ?? selectedProject?.default_preset_id));
  const shownMode = mode ?? modePreset?.session_mode ?? "act";

  // Whether the new chat's agent can open files that are not sent to the model (#270).
  const canOpenFiles = (() => {
    if (presetId && !selectedProject) {
      const preset = presetList.data?.find((p) => p.id === presetId);
      return preset && preset.builtin_groups.includes("workspace") && !!(preset.workspace_root || preset.workspace_roots?.length);
    }
    const folder = selectedProject ? selectedProject.roots.length > 0 : effWsMode === "single" && !!workspace.trim();
    if (acpAgent) return folder && acpAgent.options.expose_oort_internal_mcp;
    // A preset picked for a Project decides the tools; the folder is the Project's.
    return folder && (presetId ? !!modePreset?.builtin_groups.includes("workspace") : !selectedProject || groups.includes("workspace"));
  })();

  const placeholder = (() => {
    if (!acpAgent && shownMode === "plan") return t("plan.placeholderPlan");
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

  const reduced = useReducedMotion();
  const tools: ToolsProps = {
    groups,
    onGroups: handleGroupsChange,
    workspaceRoot: workspace,
    onWorkspaceRoot: setWorkspace,
    hideWorkspace: Boolean(selectedProject),
    skills: skillList.data ?? [],
    skillIds,
    onSkillIds: setSkillIds,
    servers: (serverList.data ?? []).filter((s) => s.is_enabled),
    serverIds,
    onServerIds: setServerIds,
    visuals,
    onVisuals: setVisuals,
    isPrivate,
  };

  return (
    <AccentScope accent={pickedBot?.accent} className="welcome">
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
        <div className="chat-top-right">
          <EverydayHeaderControls />
        </div>
      </header>
      <motion.div
        className="welcome-inner"
        initial={reduced || paneSliding() ? false : { opacity: 0, y: 8 }}
        animate={{ opacity: 1, y: 0 }}
        transition={reduced ? { duration: 0 } : fadeSlow}
      >
        <AnimatePresence mode="wait" initial={false}>
          {pickedBot ? (
            <motion.div key={pickedBot.id} className="welcome-bot" initial={reduced ? false : { opacity: 0, y: 4 }} animate={{ opacity: 1, y: 0, transition: fade }} exit={reduced ? undefined : { opacity: 0, y: -4, transition: { duration: 0.12 } }}>
              {hasPack(pickedBot) ? <BotFigure bot={pickedBot} clip="idle" size={104} /> : <BotAvatar bot={pickedBot} size={48} />}
              <h1>{botName(pickedBot)}</h1>
              {isPrivate ? <p className="welcome-private">{t("private.welcome")}</p> : pickedBot.bio && <p>{pickedBot.bio}</p>}
            </motion.div>
          ) : (
            <motion.div key="oort" className="welcome-bot" initial={reduced ? false : { opacity: 0 }} animate={{ opacity: 1, transition: fade }} exit={reduced ? undefined : { opacity: 0, transition: { duration: 0.12 } }}>
              {isPrivate ? <span className="welcome-private-mark"><EyeOffIcon size={22} /></span> : <OortMark size={36} />}
              <h1>{t(isPrivate ? "private.title" : "welcome.title")}</h1>
              {isPrivate && <p className="welcome-private">{t("private.welcome")}</p>}
            </motion.div>
          )}
        </AnimatePresence>
        {simplified && bots.length === 0 && (
          <a className="ev-welcome-hint" href="#/bots">
            {t("bots.welcomeHint")}
          </a>
        )}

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
                    aria-pressed={active}
                    onClick={() => selectProject(p.id)}
                  >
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
                aria-pressed={wsMode === "single"}
                onClick={selectSingleFolder}
              >
                <FolderOpenIcon size={13} />
                <span>{t("projects.pickerSingleFolder")}</span>
              </button>
              <button
                type="button"
                aria-pressed={wsMode === "none"}
                className={`welcome-proj-pill ${wsMode === "none" ? "active" : ""}`}
                onClick={selectNoWorkspace}
              >
                <span>{t("projects.pickerNoWorkspace")}</span>
              </button>
              <button
                type="button"
                className="welcome-proj-manage"
                aria-label={t("projects.manage")}
                title={t("projects.manage")}
                onClick={() => navigate("projects")}
              >
                <SettingsIcon size={14} />
              </button>
            </div>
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
                      <div className="welcome-root-path" title={machineUri(placeOfRoot(r), r.path)}>
                        {machineUri(placeOfRoot(r), r.path)}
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
              {machines.length > 0 && (
                <Select
                  className="welcome-host-select"
                  ariaLabel={t("ssh.root.location")}
                  icon={<ServerIcon size={13} />}
                  value={remoteHost}
                  onChange={pickPlace}
                  options={[
                    { value: "", label: t("ssh.workspace.local"), disabled: !!agentPlace },
                    ...machines.map((m) => ({
                      value: m.place,
                      label: machineLabel(t, m),
                      tag: machineHint(t, m),
                      disabled: !!agentPlace && m.place !== agentPlace,
                    })),
                  ]}
                />
              )}
              <WorkspacePathPicker
                key={remoteHost || "local"}
                machine={machineAt(remoteHost)}
                value={workspace}
                onChange={setWorkspace}
                placeholder={t("projects.rootPathPlaceholder")}
                ariaLabel={t("projects.pickerSingleFolder")}
              />
            </div>
          )}
          {agentPlace && wsMode === "single" && <p className="ssh-muted">{t("node.agentElsewhere", { name: machineAt(agentPlace)?.name ?? "?" })}</p>}
          {isolationTarget && (
            <WorktreeIsolationCard
              target={isolationTarget}
              probe={probe}
              enabled={isolate}
              onEnabled={setIsolate}
              baseRef={baseRef}
              onBaseRef={setBaseRef}
            />
          )}
        </div>

        {startingLabel && (
          <div className="thread-waiting welcome-waiting" role="status" aria-live="polite">
            <span className="thread-waiting-dot" aria-hidden="true" />
            <span>{startingLabel}</span>
          </div>
        )}
        <ErrorBar error={error} onDismiss={() => setError(null)} />
      </motion.div>
      <Composer
        draftKey={isPrivate ? NEW_PRIVATE_DRAFT : NEW_DRAFT}
        projectId={selectedProject?.id ?? null}
        busy={false}
        commands={[]}
        canOpenFiles={canOpenFiles}
        onSend={(text, _skills, ids, mentionedFiles) => start(text, ids, mentionedFiles)}
        autoFocus
        placeholder={placeholder}
        // Shift+Tab stays off while the plan switch is hidden (Everyday without Advanced).
        onToggleMode={acpAgent || (simplified && !advanced) ? undefined : () => setMode(shownMode === "plan" ? "act" : "plan")}
        mode={shownMode}
        settings={
          (showPresets || showTools) && (
            <>
              {showPresets && <PresetSetting {...presetChoice} />}
              {showTools && <ToolsSettings {...tools} />}
            </>
          )
        }
        settingsPages={showPresets ? [presetPage(t, presetChoice, pickPreset)] : undefined}
        toolCount={showTools ? countTools(tools) : 0}
        pills={
          pickedPreset && !simplified
            ? [{ id: "preset", icon: <PresetIcon preset={pickedPreset} size={16} />, label: botName(pickedPreset), hint: t("presets.clear", { name: botName(pickedPreset) }), onClear: () => pickPreset(null) }]
            : undefined
        }
        statusSlot={isolating && <WorktreeComposerPill label={t("wt.composerPill", { branch: "oort/session-…" })} />}
        botSlot={
          simplified && (
            <BotSelect
              bots={bots}
              value={presetId}
              onChange={(id) => {
                autoBot.current = true;
                setPresetId(id);
              }}
            />
          )
        }
        modelSlot={
          activePreset ? (
            botOverride.active && (
              <ModelPicker
                provider={botOverride.provider}
                model={botOverride.model}
                onModel={botOverride.onModel}
                reasoning={botOverride.effort}
                effectiveReasoning={botOverride.effectiveEffort}
                onReasoning={botOverride.onEffort}
              />
            )
          ) : (
            <ModelPicker
              provider={provider}
              providers={enabled}
              onProvider={(id) => {
                setAcpAgentId(null);
                setProviderId(id);
                setModel("");
              }}
              model={model.trim() || provider?.default_model || ""}
              onModel={(m) => setModel(m === provider?.default_model ? "" : m)}
              reasoning={reasoningEffort}
              effectiveReasoning={provider?.defaults?.reasoning_effort}
              onReasoning={setReasoningEffort}
              agents={{
                list: isPrivate ? [] : (agentList.data ?? []).filter((a) => a.enabled),
                current: acpAgent,
                onPick: (id) => {
                  setAcpAgentId(id);
                  setPresetId(null);
                },
                values: acpAgent ? (acpConfig[acpAgent.id] ?? {}) : {},
                onConfig: setAcpOption,
              }}
            />
          )
        }
      />
    </AccentScope>
  );
}
