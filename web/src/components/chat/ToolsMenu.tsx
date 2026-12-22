import { useCallback, useRef, useState, type ReactNode } from "react";
import { VISUALS, type McpServer, type Skill, type Visuals } from "../../api/types";
import { CubeIcon, FolderIcon, GlobeIcon, LayersIcon, MemoryIcon, SettingsIcon, SparkIcon, ToolIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { Popover, SegmentedControl, Switch } from "../ui";
import { WorkspacePathPicker } from "../workspace/WorkspacePathPicker";
import { baseName, stripSlash } from "../workspace/paths";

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

function Row({ icon, label, description, checked, onChange }: { icon: ReactNode; label: string; description?: string; checked: boolean; onChange: (v: boolean) => void }) {
  return (
    <div className="tools-row">
      {icon}
      <Switch checked={checked} onChange={onChange} label={label} description={description} size="sm" />
    </div>
  );
}

/** Everything a new chat can use, behind one composer button: folder, builtins, skills, MCP. */
export function ToolsMenu({
  groups,
  onGroups,
  workspaceRoot,
  onWorkspaceRoot,
  skills,
  skillIds,
  onSkillIds,
  servers,
  serverIds,
  onServerIds,
  visuals,
  onVisuals,
  hideWorkspace = false,
  isPrivate = false,
}: {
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
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const close = useCallback(() => setOpen(false), []);
  const builtin = BUILTIN.filter((g) => !isPrivate || !NOT_PRIVATE.includes(g.id));
  const workspace = !hideWorkspace && groups.includes("workspace");
  // Only what is listed counts: a deleted skill or a disabled server is not shown as on.
  const count =
    (workspace ? 1 : 0) +
    builtin.filter((g) => groups.includes(g.id)).length +
    skills.filter((s) => skillIds.includes(s.id)).length +
    servers.filter((s) => serverIds.includes(s.id)).length;
  const folder = workspaceRoot.trim() ? baseName(stripSlash(workspaceRoot.trim())) : "";

  return (
    <>
      <button ref={button} type="button" className="tool-btn" aria-haspopup="dialog" aria-expanded={open} aria-label={t("tools.button")} title={t("tools.button")} onClick={() => setOpen(!open)}>
        <ToolIcon size={14} />
        <span className="tool-label">{t("tools.button")}</span>
        <span className="tools-count">{count}</span>
      </button>
      <Popover anchor={button} open={open} onClose={close} placement="top" role="dialog" className="tools-pop">
        {!hideWorkspace && (
          <>
            <div className="tools-section">{t("tools.workspace")}</div>
            <Row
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
        {builtin.map(({ id, Icon }) => (
          <Row key={id} icon={<Icon size={16} />} label={t(`groups.${id}`)} description={t(`groups.${id}.hint`)} checked={groups.includes(id)} onChange={(v) => onGroups(toggled(groups, id, v))} />
        ))}
        {skills.length > 0 && <div className="tools-section">{t("tools.skills")}</div>}
        {skills.map((s) => (
          <Row key={s.id} icon={<SparkIcon size={16} />} label={`/${s.name}`} description={s.description} checked={skillIds.includes(s.id)} onChange={(v) => onSkillIds(toggled(skillIds, s.id, v))} />
        ))}
        {servers.length > 0 && <div className="tools-section">{t("tools.mcp")}</div>}
        {servers.map((s) => (
          <Row key={s.id} icon={<ToolIcon size={16} />} label={s.name} checked={serverIds.includes(s.id)} onChange={(v) => onServerIds(toggled(serverIds, s.id, v))} />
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
      </Popover>
    </>
  );
}
