import { VISUALS, type McpServer, type Skill, type Visuals } from "../../api/types";
import { CubeIcon, FolderIcon, GlobeIcon, LayersIcon, MemoryIcon, SettingsIcon, SparkIcon, ToolIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { SegmentedControl } from "../ui";
import { WorkspacePathPicker } from "../workspace/WorkspacePathPicker";
import { baseName, stripSlash } from "../workspace/paths";
import { SettingsSwitch } from "./ComposerSettings";

const BUILTIN = [
  { id: "memory", Icon: MemoryIcon },
  { id: "utilities", Icon: GlobeIcon },
  { id: "core_ux", Icon: LayersIcon },
  { id: "subagent", Icon: CubeIcon },
  { id: "session_control", Icon: ToolIcon },
  { id: "self_config", Icon: SettingsIcon },
] as const;

/** What would outlive a private chat (#278); the server leaves these out as well. */
const NOT_PRIVATE: readonly string[] = ["session_control", "self_config"];

const toggled = (list: string[], id: string, on: boolean) => (on ? [...list, id] : list.filter((x) => x !== id));

export interface ToolsProps {
  groups: string[];
  onGroups: (v: string[]) => void;
  workspaceRoot: string;
  onWorkspaceRoot: (v: string) => void;
  skills: Skill[];
  skillIds: string[];
  onSkillIds: (v: string[]) => void;
  servers: McpServer[];
  serverIds: string[];
  onServerIds: (v: string[]) => void;
  visuals: Visuals;
  onVisuals: (v: Visuals) => void;
  hideWorkspace?: boolean;
  isPrivate?: boolean;
}

const builtins = (isPrivate?: boolean) => BUILTIN.filter((g) => !isPrivate || !NOT_PRIVATE.includes(g.id));

/** How many tools are on. Only what is listed counts: not a deleted skill or a disabled server. */
export const countTools = ({ groups, hideWorkspace, isPrivate, skills, skillIds, servers, serverIds }: ToolsProps) =>
  (!hideWorkspace && groups.includes("workspace") ? 1 : 0) +
  builtins(isPrivate).filter((g) => groups.includes(g.id)).length +
  skills.filter((s) => skillIds.includes(s.id)).length +
  servers.filter((s) => serverIds.includes(s.id)).length;

/** Everything a new chat can use, in the composer's settings: folder, builtins, skills, MCP. */
export function ToolsSettings({ groups, onGroups, workspaceRoot, onWorkspaceRoot, skills, skillIds, onSkillIds, servers, serverIds, onServerIds, visuals, onVisuals, hideWorkspace, isPrivate }: ToolsProps) {
  const t = useT();
  const workspace = !hideWorkspace && groups.includes("workspace");
  const folder = workspaceRoot.trim() ? baseName(stripSlash(workspaceRoot.trim())) : "";
  return (
    <>
      {!hideWorkspace && (
        <>
          <div className="tools-section">{t("tools.workspace")}</div>
          <SettingsSwitch
            icon={<FolderIcon size={16} />}
            label={t("groups.workspace")}
            description={workspace && folder ? folder : t("groups.workspace.hint")}
            checked={workspace}
            onChange={(v) => onGroups(toggled(groups, "workspace", v))}
          />
          {workspace && (
            <WorkspacePathPicker className="tools-path" value={workspaceRoot} placeholder={t("groups.workspacePlaceholder")} ariaLabel={t("tools.workspace")} onChange={onWorkspaceRoot} />
          )}
        </>
      )}
      <div className="tools-section">{t("tools.builtin")}</div>
      {builtins(isPrivate).map(({ id, Icon }) => (
        <SettingsSwitch key={id} icon={<Icon size={16} />} label={t(`groups.${id}`)} description={t(`groups.${id}.hint`)} checked={groups.includes(id)} onChange={(v) => onGroups(toggled(groups, id, v))} />
      ))}
      {skills.length > 0 && <div className="tools-section">{t("tools.skills")}</div>}
      {skills.map((s) => (
        <SettingsSwitch key={s.id} icon={<SparkIcon size={16} />} label={`/${s.name}`} description={s.description} checked={skillIds.includes(s.id)} onChange={(v) => onSkillIds(toggled(skillIds, s.id, v))} />
      ))}
      {servers.length > 0 && <div className="tools-section">{t("tools.mcp")}</div>}
      {servers.map((s) => (
        <SettingsSwitch key={s.id} icon={<ToolIcon size={16} />} label={s.name} checked={serverIds.includes(s.id)} onChange={(v) => onServerIds(toggled(serverIds, s.id, v))} />
      ))}
      <div className="tools-section">{t("visuals.label")}</div>
      <div className="tools-visuals">
        <SegmentedControl<Visuals>
          full
          size="sm"
          ariaLabel={t("visuals.label")}
          value={visuals}
          onChange={onVisuals}
          options={VISUALS.map((v) => ({ value: v, label: t(`visuals.${v}`), title: t(`visuals.${v}.hint`) }))}
        />
      </div>
    </>
  );
}
