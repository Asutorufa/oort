import { useRef, useState, type ReactNode, type Ref } from "react";
import { EverydayHeaderControls } from "../components/everyday/ModeSwitch";
import { ContextPill } from "../components/everyday/ContextPill";
import { useT } from "../i18n";
import { errorText, sessions } from "../api";
import type { PlanStep, Project, SessionDetail, SessionMode } from "../api/types";
import { pendingPlan } from "../lib/plan";
import { PlanPill } from "../components/chat/PlanTracker";
import { BgTasksPill } from "../components/chat/BgTasksPill";
import { placeOfRoot, placeOfSession } from "../lib/place";
import { RemoteHeaderBadge } from "../components/chat/SshHeaderBadge";
import { acpAgentState, AcpModeControls, acpHasModeControls } from "../components/chat/AcpHeader";
import { BottomSheet } from "../components/chat/BottomSheet";
import { SessionEnvPopover } from "../components/chat/SessionEnvPopover";
import type { ThreadHandle } from "../components/chat/Thread";
import { BoltIcon, BotIcon, BranchIcon, CheckIcon, ChevronRightIcon, ClockIcon, DiffIcon, EditNoteIcon, EyeIcon, FolderOpenIcon, HistoryIcon, LayersIcon, MenuIcon, MoreIcon, PanelRightIcon, RefreshIcon, SendIcon, ShareIcon, Spinner, StopIcon, TerminalIcon } from "../brand/Icons";
import { openShare } from "../components/share/events";
import { ShareMenuItem } from "../components/share/ShareButtons";
import { Popover } from "../components/ui";
import { navigate } from "../hooks/useHashRoute";
import { acpCan } from "../api/acp";
import type { CanvasDocument } from "../components/canvas/model";
import type { WorkbenchMode } from "../components/workspace/workbench/WorkspaceWorkbenchPane";
import { useToast } from "../components/common/Toast";
import { CHANGES_SHORTCUT, INSPECTOR_SHORTCUT, TERMINAL_SHORTCUT } from "./chatViewHelpers";
import { useSimplified } from "../lib/uiMode";
import { BotAvatar } from "../components/everyday/BotAvatar";
import { botName } from "../lib/bots";
import { useTurnIntoRoutine } from "./automation/TurnIntoRoutine";
import { LibraryQuickPicker } from "./library/LibraryQuickPicker";

export interface ChatHeaderProps {
  id: string;
  detail: SessionDetail;
  project: Project | null;
  branchCount: number;
  status: string;
  failed: boolean;
  hasWorkspace: boolean;
  canTerminal: boolean;
  planSteps: PlanStep[] | null | undefined;
  planStreaming?: boolean;
  planDeltaIds?: ReadonlySet<string>;
  isPhone: boolean;
  title: string | null;
  setTitle: (v: string | null) => void;
  titleRef: React.RefObject<HTMLInputElement | null>;
  thread: React.RefObject<ThreadHandle | null>;
  patch: (body: Record<string, unknown>) => Promise<unknown>;
  refresh: () => Promise<void>;
  onListChanged: () => void;
  onOpenMenu?: () => void;
  planOpen: boolean;
  setPlanOpen: (v: boolean) => void;
  bgTasksOpen: boolean;
  setBgTasksOpen: (v: boolean) => void;
  bgTaskCount: number;
  handleBgTaskCount: (n: number) => void;
  /** Changed files in the primary Git root; `null` when there is no Git workspace. */
  changesCount: number | null;
  /** The branch of that root. */
  gitBranch: string | null;
  reloadGit: () => Promise<void>;
  workbenchMode: WorkbenchMode | null;
  openWorkbench: (mode: WorkbenchMode | null) => void;
  canvases: CanvasDocument[];
  hasCanvas: boolean;
  canvasOpen: boolean;
  toggleCanvas: () => void;
  libraryOpen: boolean;
  libraryItemId: string | null;
  onOpenLibraryItem: (id: string) => void;
  onNewLibraryNote: (sectionId?: string) => void;
  onCloseLibrary: () => void;
  terminalOpen: boolean;
  setTerminalOpen: React.Dispatch<React.SetStateAction<boolean>>;
  inspector: boolean;
  openInspector: (open: boolean) => void;
  setAcpSessionsOpen: (v: boolean) => void;
  setError: (v: string | null) => void;
  mode: SessionMode;
  /** Opens the handoff dialog (#200); absent when the session has nothing to hand off. */
  onHandOff?: () => void;
  /** Asks to refresh the chat's tools and prompt; absent for external agents and subagents. */
  onRefreshPrefix?: () => void;
}

/** A pane that can be opened beside the thread: an icon, and how much is in it. Its name is in the tooltip. */
function PaneButton({ icon, label, shortcut, count = 0, on, expanded, keep, onClick, ref }: { icon: ReactNode; label: string; shortcut?: string; count?: number; on: boolean; /** Opens a picker first. */ expanded?: boolean; /** In Everyday as well. */ keep?: boolean; onClick: () => void; ref?: Ref<HTMLButtonElement> }) {
  return (
    <button
      ref={ref}
      type="button"
      className={`pane-btn ${on || expanded ? "on" : ""} ${keep ? "ev-keep" : ""}`}
      aria-pressed={on}
      aria-haspopup={expanded === undefined ? undefined : "dialog"}
      aria-expanded={expanded}
      aria-label={count > 0 ? `${label} (${count})` : label}
      data-tip=""
      title={shortcut ? `${label} (${shortcut})` : label}
      onClick={onClick}
    >
      {icon}
      {count > 0 && <span className="pane-count">{count > 99 ? "99+" : count}</span>}
    </button>
  );
}

export function ChatHeader({
  id,
  detail,
  project,
  branchCount,
  status,
  failed,
  hasWorkspace,
  canTerminal,
  planSteps,
  planStreaming,
  planDeltaIds,
  isPhone,
  title,
  setTitle,
  titleRef,
  thread,
  patch,
  refresh,
  onListChanged,
  onOpenMenu,
  planOpen,
  setPlanOpen,
  bgTasksOpen,
  setBgTasksOpen,
  bgTaskCount,
  handleBgTaskCount,
  changesCount,
  gitBranch,
  reloadGit,
  workbenchMode,
  openWorkbench,
  canvases,
  hasCanvas,
  canvasOpen,
  toggleCanvas,
  libraryOpen,
  libraryItemId,
  onOpenLibraryItem,
  onNewLibraryNote,
  onCloseLibrary,
  terminalOpen,
  setTerminalOpen,
  inspector,
  openInspector,
  setAcpSessionsOpen,
  setError,
  mode,
  onHandOff,
  onRefreshPrefix,
}: ChatHeaderProps) {
  const t = useT();
  // Everyday keeps the header to the turn status; workspace, Git and agent context are Workbench's.
  const dev = !useSimplified();
  /** The Workspace pane (files + Git) works for a single workspace root and for multi-root Projects. */
  const hasWorkbench = hasWorkspace || !!detail.lineage.project_id;
  const toast = useToast();
  const [headerMoreOpen, setHeaderMoreOpen] = useState(false);
  const [libraryPickerOpen, setLibraryPickerOpen] = useState(false);
  const [sheetOpen, setSheetOpen] = useState(false);
  const [forking, setForking] = useState(false);
  const [disconnecting, setDisconnecting] = useState(false);
  const headerMoreRef = useRef<HTMLButtonElement>(null);
  const libraryBtnRef = useRef<HTMLButtonElement>(null);

  const acpView = detail.acp;
  const canList = !!acpView && acpCan(acpView, "list") && !!acpView.agent_id;
  const canFork = !!acpView && acpCan(acpView, "fork") && !!acpView.acp_session_id;
  const canDisconnect = !!acpView && acpView.connected;
  // A chat with something said can become a routine (#258); subagents run for a parent.
  const canShare = detail.message_count > 0;
  const canRoutine = detail.message_count > 0 && !detail.lineage.parent_session_id && !detail.ephemeral;
  const routine = useTurnIntoRoutine(detail.id);
  const forkAcp = async () => {
    setForking(true);
    try {
      const forked = await sessions.fork(id, {});
      onListChanged();
      toast(t("acp3.forked"));
      navigate("chat", forked.id);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setForking(false);
    }
  };
  const disconnectAcp = async () => {
    setDisconnecting(true);
    try {
      await sessions.disconnectAcp(id);
      await refresh();
      toast(t("acp.stoppedProcess"));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setDisconnecting(false);
    }
  };

  const headStatus: { kind: "running" | "warn" | "danger"; label: string; title?: string; onClick?: () => void } | null = failed
    ? { kind: detail.last_error?.retry_at ? "warn" : "danger", label: status, onClick: () => thread.current?.toBottom() }
    : detail.status === "needs_approval"
      ? { kind: "warn", label: status, title: t("status.jumpToPending"), onClick: () => thread.current?.toPending() }
      : detail.status === "running"
        ? { kind: "running", label: t("status.running"), onClick: () => thread.current?.toBottom() }
        : detail.status === "halted"
          ? { kind: "danger", label: status }
          : null;

  // Private chats (#278) have no name of their own.
  const shownTitle = detail.ephemeral ? t("private.title") : (title ?? detail.title);

  const remotePlaces = [placeOfSession(detail.lineage), ...(project?.roots.map(placeOfRoot) ?? [])].filter(Boolean);

  const review = pendingPlan(detail);
  // One thing at a time, the most pressing first. A turn that runs is only a dot; what waits for the user has words.
  const headMark = failed || !review ? headStatus : { kind: "warn" as const, label: t("plan.headerReview", { version: review.version }), title: t("plan.headerReviewTitle"), onClick: () => thread.current?.toPending() };
  const planDone = !!planSteps?.length && planSteps.every((s) => s.status === "done" || s.status === "skipped");
  const canHandOff = dev && !!onHandOff && !detail.handoff?.parent && detail.history.total_count > 0;
  const showContext = detail.context.max_tokens > 0;

  const summary = [
    headStatus?.label,
    detail.automation && (detail.automation.label || detail.automation.source_id),
    mode === "plan" && t("plan.modePill"),
    dev && project?.name,
    dev && acpView && (acpView.agent_name ? t("acp.badge", { name: acpView.agent_name }) : t("acp.agentGone")),
  ].filter(Boolean) as string[];
  const sheetAction = (run: () => void) => {
    setSheetOpen(false);
    run();
  };

  return (
    <>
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
          {detail.bot && (
            <button
              type="button"
              className="chat-bot-pill"
              title={t("bots.openEditor", { name: botName(detail.bot) })}
              onClick={() => navigate("bots", detail.bot?.id ?? null)}
            >
              <BotAvatar bot={detail.bot} size={18} />
              <span>{botName(detail.bot)}</span>
            </button>
          )}
          <div className="chat-head-main">
            {/* The hidden copy sizes the column, so the input hugs its text in every browser. */}
            <div className="chat-title-fit">
              <span className="chat-title" aria-hidden="true">
                {shownTitle || t("chat.titlePlaceholder")}
              </span>
              <input
                ref={titleRef}
                className="chat-title"
                size={1}
                value={shownTitle}
                readOnly={detail.ephemeral}
                placeholder={t("chat.titlePlaceholder")}
                title={shownTitle}
                onChange={(e) => setTitle(e.target.value)}
                onBlur={() => {
                  if (title !== null && title !== detail.title) void patch({ title });
                  setTitle(null);
                }}
                onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
              />
            </div>
            {isPhone
              ? summary.length > 0 && (
                  <button type="button" className={`chat-head-summary ${headStatus?.kind ?? ""}`} onClick={() => setSheetOpen(true)} aria-haspopup="dialog">
                    {headStatus && <span className="ctx-dot" />}
                    <span>{summary.join(" · ")}</span>
                  </button>
                )
              : headMark && (
                  <button type="button" className={`ctx-status head-mark ${headMark.kind}`} data-tip="" title={headMark.title ?? headMark.label} aria-label={headMark.label} disabled={!headMark.onClick} onClick={headMark.onClick}>
                    <span className="ctx-dot" />
                    {headMark.kind !== "running" && <span>{headMark.label}</span>}
                  </button>
                )}
            {!isPhone && mode === "plan" && (
              <span className="head-plan" role="img" data-tip="" aria-label={t("plan.modePill")} title={t("plan.modePill")}>
                <EditNoteIcon size={14} />
              </span>
            )}
            {!isPhone && (
              <SessionEnvPopover
                detail={detail}
                project={project}
                places={remotePlaces}
                branch={gitBranch}
                onOpen={() => void reloadGit()}
                dev={dev}
                disconnecting={disconnecting}
                onDisconnect={() => void disconnectAcp()}
                onListSessions={() => setAcpSessionsOpen(true)}
                onOpenGit={() => openWorkbench("git")}
                onMode={(mode) => void patch({ acp_mode: mode })}
                onConfig={(cid, value) => void patch({ acp_config: { [cid]: value } })}
              />
            )}
          </div>
        </div>
        <div className="chat-top-right">
          {!isPhone && !dev && <ContextPill detail={detail} open={inspector} onToggle={() => openInspector(!inspector)} />}
          <EverydayHeaderControls />
          {/* Popovers: plan and background tasks open over the thread and leave the panes alone. */}
          <div className="chat-pops">
            {planSteps && planSteps.length > 0 && (
              <PlanPill steps={planSteps} streaming={planStreaming} deltaStepIds={planDeltaIds} open={planOpen} onOpenChange={setPlanOpen} hideTrigger={isPhone} />
            )}
            <BgTasksPill
              sessionId={id}
              enabled={!!detail.lineage.workspace_root || !!detail.lineage.project_id}
              refreshKey={detail.history.total_count}
              open={bgTasksOpen}
              onOpenChange={setBgTasksOpen}
              onTaskCountChange={handleBgTaskCount}
              hideTrigger={isPhone}
            />
          </div>
          {/* Panes: what sits beside the thread. Icons, so that the row has the same width in every language. */}
          {!isPhone && (
            <div className="chat-panes" role="group" aria-label={t("head.panes")}>
              {hasWorkbench && changesCount !== null && (
                <PaneButton icon={<DiffIcon size={15} />} label={t("obs.changesTitle")} shortcut={CHANGES_SHORTCUT} count={changesCount} on={workbenchMode === "git"} onClick={() => openWorkbench(workbenchMode === "git" ? null : "git")} />
              )}
              {hasWorkbench && <PaneButton icon={<FolderOpenIcon size={15} />} label={t("wb.title")} on={workbenchMode === "files"} onClick={() => openWorkbench(workbenchMode === "files" ? null : "files")} />}
              {hasCanvas && <PaneButton keep icon={<PanelRightIcon size={15} />} label={t("canvas.title")} count={canvases.length} on={canvasOpen} onClick={toggleCanvas} />}
              {!detail.ephemeral && (
                <>
                  <PaneButton
                    keep
                    ref={libraryBtnRef}
                    icon={<LayersIcon size={15} />}
                    label={t("lib.nav")}
                    on={libraryOpen}
                    expanded={libraryPickerOpen}
                    onClick={() => (libraryOpen ? onCloseLibrary() : setLibraryPickerOpen((o) => !o))}
                  />
                  <LibraryQuickPicker
                    anchor={libraryBtnRef}
                    open={libraryPickerOpen}
                    activeId={libraryItemId}
                    align="end"
                    onClose={() => setLibraryPickerOpen(false)}
                    onSelect={onOpenLibraryItem}
                    onNewNote={onNewLibraryNote}
                  />
                </>
              )}
              {canTerminal && <PaneButton icon={<TerminalIcon size={15} />} label={t("term.title")} shortcut={TERMINAL_SHORTCUT} on={terminalOpen} onClick={() => setTerminalOpen((v) => !v)} />}
            </div>
          )}
          {isPhone ? (
            <>
              {hasCanvas && (
                <button type="button" className={`chat-canvas-pill ${canvasOpen ? "on" : ""}`} onClick={toggleCanvas} aria-pressed={canvasOpen} title={t("canvas.title")}>
                  <span>{t("canvas.title")}</span>
                  {canvases.length > 0 && <span className="mono">{canvases.length}</span>}
                </button>
              )}
            {isPhone && !detail.ephemeral && (
              <>
                <button
                  ref={libraryBtnRef}
                  type="button"
                  className={`insp-icon ${libraryOpen || libraryPickerOpen ? "on" : ""}`}
                  aria-label={t("lib.nav")}
                  title={t("lib.nav")}
                  onClick={() => {
                    if (libraryOpen) onCloseLibrary();
                    else setLibraryPickerOpen((o) => !o);
                  }}
                >
                  <LayersIcon size={15} />
                </button>
                <LibraryQuickPicker
                  anchor={libraryBtnRef}
                  open={libraryPickerOpen}
                  activeId={libraryItemId}
                  align="end"
                  onClose={() => setLibraryPickerOpen(false)}
                  onSelect={onOpenLibraryItem}
                  onNewNote={onNewLibraryNote}
                />
              </>
            )}
            <button
                type="button"
                className={`insp-icon ${sheetOpen ? "on" : ""}`}
                onClick={() => setSheetOpen(true)}
                aria-expanded={sheetOpen}
                aria-haspopup="dialog"
                aria-label={t("chat.moreActions")}
                title={t("chat.moreActions")}
              >
                <MoreIcon size={16} />
              </button>
            </>
          ) : (
            <>
              <span className="chat-top-div" aria-hidden="true" />
              {/* An external agent may not say how much context it has: then there is no ring to show. */}
              {dev && (showContext ? (
                <ContextPill detail={detail} open={inspector} onToggle={() => openInspector(!inspector)} />
              ) : (
                <PaneButton icon={<EyeIcon size={15} />} label={t("chat.inspector")} shortcut={INSPECTOR_SHORTCUT} on={inspector} onClick={() => openInspector(!inspector)} />
              ))}
              {(canFork || canHandOff || (!dev && canDisconnect) || canRoutine || onRefreshPrefix || canShare || planDone || bgTaskCount > 0) && (
                <>
                  <button
                    ref={headerMoreRef}
                    type="button"
                    className={`insp-icon ${headerMoreOpen ? "on" : ""}`}
                    onClick={() => setHeaderMoreOpen((o) => !o)}
                    aria-expanded={headerMoreOpen}
                    aria-haspopup="menu"
                    aria-label={t("chat.moreActions")}
                    title={t("chat.moreActions")}
                  >
                    <MoreIcon size={16} />
                  </button>
                  <Popover anchor={headerMoreRef} open={headerMoreOpen} onClose={() => setHeaderMoreOpen(false)} placement="bottom" align="end" className="menu-pop" role="menu">
                    <div className="menu-list">
                      {canShare && <ShareMenuItem icon sessionId={detail.id} title={shownTitle} accent={detail.bot?.accent} onPick={() => setHeaderMoreOpen(false)} />}
                      {canRoutine && (
                        <button
                          type="button"
                          role="menuitem"
                          className="menu-item"
                          disabled={routine.busy}
                          title={t("sched.turnIntoRoutineHint")}
                          onClick={() => {
                            setHeaderMoreOpen(false);
                            void routine.start();
                          }}
                        >
                          {routine.busy ? <Spinner size={14} /> : <ClockIcon size={14} />}
                          <span className="menu-item-label">{routine.busy ? t("sched.drafting") : t("sched.turnIntoRoutine")}</span>
                        </button>
                      )}
                      {canHandOff && (
                        <button
                          type="button"
                          role="menuitem"
                          className="menu-item"
                          title={t("handoff.buttonTitle")}
                          onClick={() => {
                            setHeaderMoreOpen(false);
                            onHandOff();
                          }}
                        >
                          <SendIcon size={14} />
                          <span className="menu-item-label">{t("handoff.button")}</span>
                        </button>
                      )}
                      {canFork && (
                        <button
                          type="button"
                          role="menuitem"
                          className="menu-item"
                          disabled={forking}
                          title={t("acp3.forkTitle")}
                          onClick={() => {
                            setHeaderMoreOpen(false);
                            void forkAcp();
                          }}
                        >
                          {forking ? <Spinner size={14} /> : <BranchIcon size={14} />}
                          <span className="menu-item-label">{t("head.forkAcp")}</span>
                        </button>
                      )}
                      {onRefreshPrefix && (
                        <button
                          type="button"
                          role="menuitem"
                          className="menu-item"
                          title={t("refresh.hint")}
                          onClick={() => {
                            setHeaderMoreOpen(false);
                            onRefreshPrefix();
                          }}
                        >
                          <RefreshIcon size={14} />
                          <span className="menu-item-label">{t("refresh.action")}</span>
                        </button>
                      )}
                      {planDone && (
                        <button
                          type="button"
                          role="menuitem"
                          className="menu-item"
                          onClick={() => {
                            setHeaderMoreOpen(false);
                            setPlanOpen(true);
                          }}
                        >
                          <CheckIcon size={14} />
                          <span className="menu-item-label">{t("plan.title")}</span>
                        </button>
                      )}
                      {bgTaskCount > 0 && (
                        <button
                          type="button"
                          role="menuitem"
                          className="menu-item"
                          onClick={() => {
                            setHeaderMoreOpen(false);
                            setBgTasksOpen(true);
                          }}
                        >
                          <BoltIcon size={14} />
                          <span className="menu-item-label">{t("head.bgTasks", { count: bgTaskCount })}</span>
                        </button>
                      )}
                      {/* In Workbench it is beside the agent, in the environment. */}
                      {!dev && canDisconnect && (
                        <button
                          type="button"
                          role="menuitem"
                          className="menu-item danger-item"
                          disabled={disconnecting}
                          title={t("acp.stopProcessTitle")}
                          onClick={() => {
                            setHeaderMoreOpen(false);
                            void disconnectAcp();
                          }}
                        >
                          {disconnecting ? <Spinner size={14} /> : <StopIcon size={14} />}
                          <span className="menu-item-label">{t("acp.stopProcess")}</span>
                        </button>
                      )}
                    </div>
                  </Popover>
                </>
              )}
            </>
          )}
        </div>
      </header>
      {isPhone && (
        <BottomSheet
          open={sheetOpen}
          onClose={() => setSheetOpen(false)}
          title={t("head.sheetTitle")}
          badge={
            headStatus && (
              <span className={`ctx-status ${headStatus.kind}`}>
                <span className="ctx-dot" />
                {headStatus.label}
              </span>
            )
          }
        >
          {dev && (acpView || project || detail.lineage.worktree || remotePlaces.length > 0) && (
            <div className="sheet-group">
              {acpView && (
                <button type="button" className={`sheet-row acp-agent ${acpAgentState(acpView)}`} onClick={() => acpView.agent_id && navigate("acp", acpView.agent_id)}>
                  <BotIcon size={18} />
                  <span className="sheet-row-text">
                    <span>{acpView.agent_name ? t("acp.badge", { name: acpView.agent_name }) : t("acp.agentGone")}</span>
                  </span>
                  <ChevronRightIcon size={16} />
                </button>
              )}
              {canList && (
                <button type="button" className="sheet-row" onClick={() => sheetAction(() => setAcpSessionsOpen(true))}>
                  <HistoryIcon size={18} />
                  <span className="sheet-row-text">
                    <span>{t("acp3.sessions.open")}</span>
                    <span className="sheet-row-sub">{t("head.acpSessionsSub")}</span>
                  </span>
                  <ChevronRightIcon size={16} />
                </button>
              )}
              {acpView && acpHasModeControls(acpView) && (
                <div className="sheet-row">
                  <LayersIcon size={18} />
                  <span className="sheet-row-ctrls">
                    <AcpModeControls acp={acpView} onMode={(mode) => void patch({ acp_mode: mode })} onConfig={(cid, value) => void patch({ acp_config: { [cid]: value } })} />
                  </span>
                </div>
              )}
              {(project || detail.lineage.worktree) && (
                <button
                  type="button"
                  className="sheet-row"
                  onClick={() => sheetAction(() => (project ? navigate("projects", project.id) : openWorkbench("git")))}
                >
                  <FolderOpenIcon size={18} />
                  <span className="sheet-row-text">
                    <span>{project ? t("projects.headerBadge", { name: project.name, count: t("projects.rootCount", { count: project.roots.length }) }) : detail.lineage.worktree?.branch}</span>
                    {project && (detail.lineage.worktree || branchCount > 1) && (
                      <span className="sheet-row-sub mono">{[detail.lineage.worktree?.branch, branchCount > 1 && t("branch.countTooltip", { count: branchCount })].filter(Boolean).join(" · ")}</span>
                    )}
                  </span>
                  <ChevronRightIcon size={16} />
                </button>
              )}
              {remotePlaces.length > 0 && (
                <div className="sheet-row sheet-row-ssh">
                  <RemoteHeaderBadge places={remotePlaces} />
                </div>
              )}
            </div>
          )}
          <div className="sheet-tiles">
            {dev && hasWorkbench && (
              <button type="button" className={`sheet-tile ${workbenchMode === "files" ? "on" : ""}`} onClick={() => sheetAction(() => openWorkbench("files"))}>
                <FolderOpenIcon size={16} />
                <span>{t("wb.title")}</span>
              </button>
            )}
            {dev && hasWorkbench && (
              <button type="button" className={`sheet-tile ${workbenchMode === "git" ? "on" : ""}`} onClick={() => sheetAction(() => openWorkbench("git"))}>
                <span>{t("wb.git")}</span>
                {!!changesCount && <span className="obs-pill-count">{changesCount}</span>}
              </button>
            )}
            {planSteps && planSteps.length > 0 && (
              <button type="button" className="sheet-tile" onClick={() => sheetAction(() => setPlanOpen(true))}>
                <span>{t("plan.title")}</span>
                <span className="obs-pill-count">
                  {planSteps.filter((st) => st.status === "done" || st.status === "skipped").length}/{planSteps.length}
                </span>
              </button>
            )}
            {hasWorkspace && bgTaskCount > 0 && (
              <button type="button" className="sheet-tile" onClick={() => sheetAction(() => setBgTasksOpen(true))}>
                <span>{t("obs.bgTasks")}</span>
                <span className="obs-pill-count">{bgTaskCount}</span>
              </button>
            )}
            {dev && canTerminal && (
              <button type="button" className={`sheet-tile ${terminalOpen ? "on" : ""}`} onClick={() => sheetAction(() => setTerminalOpen((v) => !v))}>
                <TerminalIcon size={16} />
                <span>{t("term.title")}</span>
              </button>
            )}
            {dev && (
              <button type="button" className={`sheet-tile ${inspector ? "on" : ""}`} onClick={() => sheetAction(() => openInspector(!inspector))}>
                <EyeIcon size={16} />
                <span>{t("chat.inspector")}</span>
              </button>
            )}
            {canShare && (
              <button type="button" className="sheet-tile" onClick={() => sheetAction(() => openShare({ type: "conversation", sessionId: detail.id, title: shownTitle, accent: detail.bot?.accent }))}>
                <ShareIcon size={16} />
                <span>{t("share.action")}</span>
              </button>
            )}
            {canRoutine && (
              <button type="button" className="sheet-tile" disabled={routine.busy} title={t("sched.turnIntoRoutineHint")} onClick={() => sheetAction(() => void routine.start())}>
                {routine.busy ? <Spinner size={16} /> : <ClockIcon size={16} />}
                <span>{t("sched.turnIntoRoutine")}</span>
              </button>
            )}
            {onRefreshPrefix && (
              <button type="button" className="sheet-tile" title={t("refresh.hint")} onClick={() => sheetAction(onRefreshPrefix)}>
                <RefreshIcon size={16} />
                <span>{t("refresh.action")}</span>
              </button>
            )}
            {dev && onHandOff && (
              <button type="button" className="sheet-tile" onClick={() => sheetAction(onHandOff)}>
                <ShareIcon size={16} />
                <span>{t("handoff.button")}</span>
              </button>
            )}
            {dev && canFork && (
              <button type="button" className="sheet-tile" disabled={forking} title={t("acp3.forkTitle")} onClick={() => sheetAction(() => void forkAcp())}>
                {forking ? <Spinner size={16} /> : <BranchIcon size={16} />}
                <span>{branchCount > 1 ? t("fork.btnCount", { count: branchCount }) : t("head.forkAcp")}</span>
              </button>
            )}
            {dev && canDisconnect && (
              <button type="button" className="sheet-tile" disabled={disconnecting} title={t("acp.stopProcessTitle")} onClick={() => sheetAction(() => void disconnectAcp())}>
                {disconnecting ? <Spinner size={16} /> : <StopIcon size={16} />}
                <span>{t("acp.stopProcess")}</span>
              </button>
            )}
          </div>
        </BottomSheet>
      )}
      {routine.dialog}
    </>
  );
}
