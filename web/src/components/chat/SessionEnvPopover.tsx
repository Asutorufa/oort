import { useRef, useState, type ReactNode } from "react";
import { acpCan } from "../../api/acp";
import type { Project, SessionDetail } from "../../api/types";
import { BotIcon, BranchIcon, ChevronDown, ChevronRightIcon, ClockIcon, FolderIcon, FolderOpenIcon, HistoryIcon, Spinner, StopIcon } from "../../brand/Icons";
import { navigate } from "../../hooks/useHashRoute";
import { useT } from "../../i18n";
import type { Place } from "../../lib/place";
import { Popover, Select, Switch } from "../ui";
import { choices, splitAcpConfig, type AcpConfigChange } from "./AcpConfig";
import { acpAgentState } from "./AcpHeader";
import { AutomationFacts, AutomationPill } from "./automation/cards";
import { RemoteHeaderBadge } from "./SshHeaderBadge";

/** The last part of a path, on any system. */
const folderName = (path: string) => path.split(/[\\/]/).filter(Boolean).pop() ?? path;

/** A row that opens something else, or only says something when it has no `onClick`. */
function EnvRow({ icon, label, sub, title, className = "", onClick, end }: { icon: ReactNode; label: ReactNode; sub?: ReactNode; title?: string; className?: string; onClick?: () => void; end?: ReactNode }) {
  const inside = (
    <>
      <span className="env-row-icon">{icon}</span>
      <span className="env-row-text">
        <span>{label}</span>
        {sub && <span className="env-row-sub">{sub}</span>}
      </span>
    </>
  );
  return (
    <div className={`env-row ${className}`}>
      {onClick ? (
        <button type="button" className="env-row-main" title={title} onClick={onClick}>
          {inside}
          <ChevronRightIcon size={13} />
        </button>
      ) : (
        <span className="env-row-main" title={title}>
          {inside}
        </span>
      )}
      {end}
    </div>
  );
}

/**
 * Where a chat works and with whom, behind one quiet button beside its title (`yuhaiin · Codex`): the
 * project and its roots, branch, remote hosts, the external agent with its options, the automation that
 * started it. New facts and options of a session become rows here, never items of the title bar. Phones
 * have the same in the session sheet (`ChatHeader`).
 */
export function SessionEnvPopover({
  detail,
  project,
  places,
  branch,
  onOpen,
  dev,
  disconnecting,
  onDisconnect,
  onListSessions,
  onOpenGit,
  onMode,
  onConfig,
}: {
  detail: SessionDetail;
  project: Project | null;
  /** The other machines the session works on. */
  places: Place[];
  /** The branch of the primary root, when it is a Git repository. */
  branch: string | null;
  onOpen: () => void;
  /** Workbench; Everyday only hears of the automation. */
  dev: boolean;
  disconnecting: boolean;
  onDisconnect: () => void;
  onListSessions: () => void;
  onOpenGit: () => void;
  onMode: (mode: string) => void;
  onConfig: AcpConfigChange;
}) {
  const t = useT();
  const trigger = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const { automation } = detail;
  const worktree = dev ? detail.lineage.worktree : null;
  const acp = dev ? detail.acp : null;
  // A worktree lies in a folder of Oort's own: what counts is where it was taken from.
  const root = dev && !project ? detail.lineage.workspace_root : null;
  const shownProject = dev ? project : null;

  const place = shownProject?.name ?? (worktree ? folderName(worktree.source_path) : root && folderName(root));
  const agent = acp && (acp.agent_name ?? t("acp.agentGone"));
  const run = automation && (automation.label || automation.source_id);
  const label = [place, agent, !place && !agent && run].filter(Boolean).join(" · ");
  if (!label) return null;

  const state = acp && acpAgentState(acp);
  const { rest, hasModeOption } = acp ? splitAcpConfig(acp) : { rest: [], hasModeOption: false };
  const modes = hasModeOption ? [] : (acp?.modes ?? []);
  const canList = !!acp?.agent_id && acpCan(acp, "list");
  const close = () => {
    // Before its rows are gone, and the keyboard's place with them.
    if (document.activeElement?.closest(".env-pop")) trigger.current?.focus();
    setOpen(false);
  };
  /** Leaves the popover for what it opens. */
  const go = (run: () => void) => () => {
    setOpen(false);
    run();
  };

  return (
    <>
      <button
        ref={trigger}
        type="button"
        className={`env-trigger ${open ? "open" : ""}`}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={`${t("head.env")}: ${label}`}
        title={label}
        onClick={() => {
          if (!open) onOpen();
          setOpen(!open);
        }}
      >
        {place ? <FolderOpenIcon size={13} /> : agent ? <BotIcon size={13} /> : <ClockIcon size={13} />}
        <span>{label}</span>
        <ChevronDown size={12} />
      </button>
      <Popover anchor={trigger} open={open} onClose={close} placement="bottom" align="start" role="dialog" className="env-pop">
        {(shownProject || root || worktree || (dev && places.length > 0)) && (
          <section className="env-group" aria-label={t("wb.title")}>
            <h3>{t("wb.title")}</h3>
            {shownProject && (
              <EnvRow
                icon={<FolderOpenIcon size={15} />}
                label={shownProject.name}
                sub={t("projects.rootCount", { count: shownProject.roots.length })}
                title={shownProject.description ?? t("projects.manage")}
                onClick={go(() => navigate("projects", shownProject.id))}
              />
            )}
            {shownProject && shownProject.roots.length > 1 && (
              <ul className="env-roots">
                {shownProject.roots.map((r) => (
                  <li key={r.id} title={r.path}>
                    <FolderIcon size={13} />
                    <span>{r.alias}</span>
                    {/* The end of a path tells it apart, so the start is what gives way. */}
                    <span className="mono">
                      <bdi>{r.path}</bdi>
                    </span>
                  </li>
                ))}
              </ul>
            )}
            {root && !worktree && <EnvRow icon={<FolderOpenIcon size={15} />} label={folderName(root)} sub={<span className="mono">{root}</span>} title={root} />}
            {worktree && (
              <EnvRow
                icon={<BranchIcon size={15} />}
                label={<span className="mono">{worktree.branch}</span>}
                sub={t("head.worktreeOf", { base: worktree.base_ref })}
                title={t("wt.pillTitle", { path: worktree.path, base: worktree.base_ref })}
                onClick={go(onOpenGit)}
              />
            )}
            {!worktree && branch && <EnvRow icon={<BranchIcon size={15} />} label={<span className="mono">{branch}</span>} title={t("obs.changesTitle")} onClick={go(onOpenGit)} />}
            {dev && places.length > 0 && <RemoteHeaderBadge places={places} />}
          </section>
        )}
        {acp && (
          <section className="env-group" aria-label={t("head.agent")}>
            <h3>{t("head.agent")}</h3>
            <EnvRow
              className={`env-agent ${state}`}
              icon={<BotIcon size={15} />}
              label={agent}
              sub={[
                "ACP",
                state !== "gone" && t(state === "on" ? "acp.connected" : "acp.idle"),
                acp.usage?.cost && `${acp.usage.cost.amount.toFixed(2)} ${acp.usage.cost.currency}`,
              ].filter(Boolean).join(" · ")}
              onClick={acp.agent_id ? go(() => navigate("acp", acp.agent_id)) : undefined}
              end={
                acp.connected && (
                  <button type="button" className="env-stop" disabled={disconnecting} title={t("acp.stopProcessTitle")} aria-label={t("acp.stopProcess")} onClick={onDisconnect}>
                    {disconnecting ? <Spinner size={13} /> : <StopIcon size={13} />}
                  </button>
                )
              }
            />
            {canList && <EnvRow icon={<HistoryIcon size={15} />} label={t("acp3.sessions.open")} sub={t("head.acpSessionsSub")} onClick={go(onListSessions)} />}
            {modes.length > 0 && (
              <div className="env-option">
                <span>{t("acp.mode")}</span>
                <Select<string>
                  variant="tool"
                  align="end"
                  ariaLabel={t("acp.mode")}
                  value={acp.mode}
                  onChange={(v) => v !== acp.mode && onMode(v)}
                  options={modes.map((m) => ({ value: m.id, label: m.name, description: m.description ?? undefined }))}
                />
              </div>
            )}
            {rest.map((o) => (
              <div key={o.id} className="env-option" title={o.description ?? undefined}>
                <span>{o.name}</span>
                {o.type === "select" ? (
                  <Select<string> variant="tool" align="end" ariaLabel={o.name} value={o.current_value} onChange={(v) => v !== o.current_value && onConfig(o.id, v)} options={choices(o)} />
                ) : (
                  <Switch size="sm" ariaLabel={o.name} checked={o.current_value} onChange={(v) => void onConfig(o.id, v)} />
                )}
              </div>
            ))}
          </section>
        )}
        {automation && (
          <section className="env-group" aria-label={t("head.automation")}>
            <h3>{t("head.automation")}</h3>
            <EnvRow icon={<ClockIcon size={15} />} label={<AutomationPill run={automation} />} sub={<AutomationFacts run={automation} />} />
          </section>
        )}
      </Popover>
    </>
  );
}
