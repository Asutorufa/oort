import { motion } from "motion/react";
import { useEffect, useState } from "react";
import { errorText, mcpServers, presets, providers, sessions, skills } from "../../api";
import { VISUALS, type CreateSessionRequest, type Visuals } from "../../api/types";
import { MenuIcon } from "../../brand/Icons";
import { OortMark } from "../../brand/OortMark";
import { useOnReturn } from "../../hooks/useOnReturn";
import { useResource } from "../../hooks/useResource";
import { ErrorBar } from "../common";
import { Composer } from "./Composer";
import { clearModelLists } from "../../lib/modelList";
import { ModelPicker } from "./ModelPicker";
import { ToolsMenu } from "./ToolsMenu";
import { useT } from "../../i18n";
import { NEW_DRAFT } from "../../lib/drafts";
import { fadeSlow } from "../../lib/motion";

/** The new-chat screen: pick a preset (or set the model and tools in the composer) and just start typing. */
export function Welcome({
  visible,
  onCreated,
  onOpenMenu,
}: {
  visible: boolean;
  onCreated: (id: string) => void;
  onOpenMenu?: () => void;
}) {
  const presetList = useResource(presets.list);
  const providerList = useResource(providers.list);
  const serverList = useResource(mcpServers.list);
  const skillList = useResource(skills.list);
  const [presetId, setPresetId] = useState<string | null>(null);
  const t = useT();
  const [providerId, setProviderId] = useState<string>("");
  const [model, setModel] = useState("");
  const [skillIds, setSkillIds] = useState<string[]>([]);
  const [serverIds, setServerIds] = useState<string[]>([]);
  const [groups, setGroups] = useState<string[]>(() => JSON.parse(localStorage.getItem("oort.groups") ?? '["core_ux","memory","utilities"]'));
  const [workspace, setWorkspace] = useState(() => localStorage.getItem("oort.workspace") ?? "");
  const [visuals, setVisuals] = useState<Visuals>(() => VISUALS.find((v) => v === localStorage.getItem("oort.visuals")) ?? "auto");
  const [error, setError] = useState<string | null>(null);
  useOnReturn(visible, () => {
    presetList.reload();
    providerList.reload();
    serverList.reload();
    skillList.reload();
    clearModelLists();
  });

  // A preset deleted in settings is no longer selected.
  useEffect(() => {
    if (presetId && presetList.data && !presetList.data.some((p) => p.id === presetId)) setPresetId(null);
  }, [presetId, presetList.data]);

  const enabled = (providerList.data ?? []).filter((p) => p.is_enabled);
  const provider = enabled.find((p) => p.id === providerId) ?? enabled[0];

  const start = async (message: string, attachment_ids: string[]) => {
    setError(null);
    const req: CreateSessionRequest = presetId
      ? { preset_id: presetId, message, attachment_ids }
      : {
          provider_id: provider?.id,
          model: model.trim() || undefined,
          skill_ids: skillIds,
          mcp_server_ids: serverIds,
          builtin_groups: groups,
          workspace_root: groups.includes("workspace") ? workspace.trim() : undefined,
          visuals,
          message,
          attachment_ids,
        };
    localStorage.setItem("oort.groups", JSON.stringify(groups));
    localStorage.setItem("oort.workspace", workspace);
    localStorage.setItem("oort.visuals", visuals);
    try {
      const d = await sessions.create(req);
      onCreated(d.id);
    } catch (e) {
      setError(errorText(e));
      throw e;
    }
  };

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
        {(presetList.data ?? []).length > 0 && (
          <div className="preset-row">
            {(presetList.data ?? []).map((p) => (
              <button key={p.id} className={`preset-chip ${presetId === p.id ? "on" : ""}`} onClick={() => setPresetId(presetId === p.id ? null : p.id)} title={p.description}>
                {p.name}
              </button>
            ))}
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
        placeholder={t("composer.placeholderNew")}
        // A preset fixes the model and tools, so neither control is offered with one.
        toolsSlot={
          !presetId && (
            <ToolsMenu
              groups={groups}
              onGroups={setGroups}
              workspaceRoot={workspace}
              onWorkspaceRoot={setWorkspace}
              skills={skillList.data ?? []}
              skillIds={skillIds}
              onSkillIds={setSkillIds}
              servers={(serverList.data ?? []).filter((s) => s.is_enabled)}
              serverIds={serverIds}
              onServerIds={setServerIds}
              visuals={visuals}
              onVisuals={setVisuals}
            />
          )
        }
        modelSlot={!presetId && <ModelPicker providers={enabled} provider={provider} model={model} onProvider={setProviderId} onModel={setModel} />}
      />
    </motion.div>
  );
}
