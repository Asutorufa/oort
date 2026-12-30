import { Fragment, useRef, useState, type ReactNode } from "react";
import { EverydayHeaderControls } from "../components/everyday/ModeSwitch";
import { ContextPill } from "../components/everyday/ContextPill";
import { useT } from "../i18n";
import { errorText, sessions } from "../api";
import type { PlanStep, Project, SessionDetail, SessionMode } from "../api/types";
import { pendingPlan } from "../lib/plan";
import { PlanPill } from "../components/chat/PlanTracker";
import { BgTasksPill } from "../components/chat/BgTasksPill";
import { SshHeaderBadge } from "../components/chat/SshHeaderBadge";
import { AcpAgentBadge, acpAgentState, AcpModeControls, acpHasModeControls } from "../components/chat/AcpHeader";
import { BottomSheet } from "../components/chat/BottomSheet";
import { AutomationFacts, AutomationPill } from "../components/chat/automation/cards";
import { WorktreeHeaderPill } from "../components/chat/WorktreeHeaderPill";
import type { ThreadHandle } from "../components/chat/Thread";
import { BotIcon, BranchIcon, ChevronRightIcon, ClockIcon, EyeIcon, EyeOffIcon, FolderOpenIcon, HistoryIcon, LayersIcon, MenuIcon, MoreIcon, RefreshIcon, ShareIcon, Spinner, StopIcon, TerminalIcon } from "../brand/Icons";
import { openShare } from "../components/share/events";
import { ShareMenuItem } from "../components/share/ShareButtons";
import { Popover } from "../components/ui";
import { navigate } from "../hooks/useHashRoute";
import { AcpSessionListButton } from "../components/chat/AcpPhase3Chat";
import { acpCan } from "../api/acp";
import type { CanvasDocument } from "../components/canvas/model";
import type { WorkbenchMode } from "../components/workspace/workbench/WorkspaceWorkbenchPane";
import { useToast } from "../components/common/Toast";
import { TERMINAL_SHORTCUT } from "./chatViewHelpers";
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
  isTablet: boolean;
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
  workbenchMode: WorkbenchMode | null;
  openWorkbench: (mode: WorkbenchMode | null) => void;
  canvases: CanvasDocument[];
  hasCanvas: boolean;
  canvasOpen: boolean;
  toggleCanvas: () => void;
  libraryOpen: boolean;
  libraryItemId: string | null;
  onOpenLibraryItem: (id: string) => void;
  onNewLibraryNote: () => void;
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
  isTablet,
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

  const sshHostIds = [
    ...(detail.lineage.workspace_ssh_host_id ? [detail.lineage.workspace_ssh_host_id] : []),
    ...(project?.roots.flatMap((r) => (r.ssh_host_id ? [r.ssh_host_id] : [])) ?? []),
  ];

  const ctx: { group: "status" | "ws" | "acp"; node: ReactNode }[] = [];
  const push = (group: "status" | "ws" | "acp", node: ReactNode) => {
    if (dev || group === "status") ctx.push({ group, node });
  };
  if (headStatus)
    push(
      "status",
      <button type="button" className={`ctx-item ctx-status ${headStatus.kind}`} title={headStatus.title} disabled={!headStatus.onClick} onClick={headStatus.onClick}>
        <span className="ctx-dot" />
        <span>{headStatus.label}</span>
      </button>,
    );
  if (detail.ephemeral)
    push(
      "status",
      <span className="ctx-item" title={t("private.barDetail")}>
        <EyeOffIcon size={13} />
        <span>{t("private.badge")}</span>
      </span>,
    );
  const automation = detail.automation;
  if (automation?.source === "schedule") push("status", <AutomationPill run={automation} />);
  const review = pendingPlan(detail);
  if (mode === "plan")
    push(
      "status",
      <span className="ctx-item plan-mode-pill" title={t("plan.modePillTitle")}>
        <span className="ctx-dot" />
        <span>{t("plan.modePill")}</span>
      </span>,
    );
  if (review)
    push(
      "status",
      <button type="button" className="ctx-item plan-review-pill mono" title={t("plan.headerReviewTitle")} onClick={() => thread.current?.toPending()}>
        {t("plan.headerReview", { version: review.version })}
      </button>,
    );
  if (sshHostIds.length > 0) push("ws", <SshHeaderBadge compact hostIds={sshHostIds} />);
  if (project)
    push(
      "ws",
      <button type="button" className="ctx-item" onClick={() => navigate("projects", project.id)} title={project.description ?? project.name}>
        <FolderOpenIcon size={13} />
        <span>{project.name}</span>
        <span className="ctx-muted">· {t("projects.rootCount", { count: project.roots.length })}</span>
      </button>,
    );
  if (detail.lineage.worktree) push("ws", <WorktreeHeaderPill worktree={detail.lineage.worktree} compact onClick={() => openWorkbench("git")} />);
  if (automation?.source === "trigger") push("ws", <AutomationPill run={automation} />);
  if (automation) push("ws", <AutomationFacts run={automation} />);
  if (branchCount > 1)
    push(
      "ws",
      <span className="ctx-item" title={t("branch.countTooltip", { count: branchCount })}>
        <BranchIcon size={13} />
        <span className="mono">{branchCount}</span>
      </span>,
    );
  if (acpView) {
    push("ws", <AcpAgentBadge acp={acpView} onDisconnect={canDisconnect ? () => void disconnectAcp() : undefined} disconnecting={disconnecting} />);
    if (canList) push("acp", <AcpSessionListButton onList={() => setAcpSessionsOpen(true)} />);
    if (acpHasModeControls(acpView))
      push(
        "acp",
        <span className="ctx-group">
          <AcpModeControls acp={acpView} compact={isTablet} onMode={(mode) => void patch({ acp_mode: mode })} onConfig={(cid, value) => void patch({ acp_config: { [cid]: value } })} />
        </span>,
      );
  }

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

  const pendingProjectCtx = dev && !project && !!detail.lineage.project_id;
  const hasCtxRow = ctx.length > 0 || pendingProjectCtx;

  return (
    <>
      <header className={`chat-top ${!isPhone && hasCtxRow ? "two-row" : ""}`}>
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
              : hasCtxRow && (
                  <div
                    className={`chat-ctx ${automation ? "automated" : ""}`}
                    onWheel={(e) => {
                      // A plain mouse wheel scrolls the one-line context row sideways.
                      if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) e.currentTarget.scrollLeft += e.deltaY;
                    }}
                  >
                    {ctx.length === 0 && pendingProjectCtx && (
                      <span className="ctx-item" aria-hidden="true" style={{ visibility: "hidden" }}>
                        &nbsp;
                      </span>
                    )}
                    {ctx.map(({ group, node }, i) => (
                      <Fragment key={i}>
                        {i > 0 &&
                          (group !== ctx[i - 1].group ? (
                            <span className="ctx-bar" aria-hidden="true" />
                          ) : (
                            <span className="ctx-sep" aria-hidden="true">
                              ·
                            </span>
                          ))}
                        {node}
                      </Fragment>
                    ))}
                  </div>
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
            {/* With a handoff bar below, that is where the next one starts. */}
            {!isPhone && onHandOff && !detail.handoff?.parent && detail.history.total_count > 0 && (
              <button type="button" className="btn ghost nowrap handoff-head-btn" title={t("handoff.buttonTitle")} onClick={onHandOff}>
                <ShareIcon size={13} />
                {!isTablet && <span>{t("handoff.button")}</span>}
              </button>
            )}
            {!isPhone && canFork && (
              <button
                type="button"
                className="btn ghost nowrap fork-head-btn"
                disabled={forking}
                title={t("acp3.forkTitle")}
                onClick={() => void forkAcp()}
              >
                {forking ? <Spinner size={12} /> : <BranchIcon size={13} />}
                <span>{branchCount > 1 ? t("fork.btnCount", { count: branchCount }) : t("fork.btn")}</span>
              </button>
            )}
          </div>
          {/* Panes: Changes, Canvas and Terminal switch what sits beside the thread. */}
          <div className="chat-panes" role="group" aria-label={t("head.panes")}>
            {!isPhone && hasWorkbench && changesCount !== null && (
              <button
                type="button"
                className={`btn ghost nowrap ${workbenchMode === "git" ? "on" : ""}`}
                onClick={() => openWorkbench(workbenchMode === "git" ? null : "git")}
                aria-pressed={workbenchMode === "git"}
                title={t("obs.changesTitle")}
              >
                <span>{t("obs.changes")}</span>
                {changesCount > 0 && <span className="obs-pill-count">{changesCount}</span>}
              </button>
            )}
            {!isPhone && hasWorkbench && (
              <button
                type="button"
                className={`btn ghost nowrap ${workbenchMode === "files" ? "on" : ""}`}
                onClick={() => openWorkbench(workbenchMode === "files" ? null : "files")}
                aria-pressed={workbenchMode === "files"}
                title={t("wb.title")}
              >
                <FolderOpenIcon size={14} />
                {!isTablet && <span>{t("wb.title")}</span>}
              </button>
            )}
            {!isPhone && hasCanvas && (
              <button type="button" className={`btn ghost nowrap ev-keep ${canvasOpen ? "on" : ""}`} onClick={toggleCanvas} aria-pressed={canvasOpen} title={t("canvas.title")}>
                <span>{t("canvas.title")}</span>
                {canvases.length > 0 && <span className="obs-pill-count">{canvases.length}</span>}
              </button>
            )}
            {!isPhone && !detail.ephemeral && (
              <>
                <button
                  ref={libraryBtnRef}
                  type="button"
                  className={`btn ghost nowrap ev-keep ${libraryOpen || libraryPickerOpen ? "on" : ""}`}
                  aria-pressed={libraryOpen}
                  aria-haspopup="dialog"
                  aria-expanded={libraryPickerOpen}
                  title={t("lib.nav")}
                  onClick={() => {
                    if (libraryOpen) {
                      onCloseLibrary();
                    } else {
                      setLibraryPickerOpen((o) => !o);
                    }
                  }}
                >
                  <LayersIcon size={14} />
                  {!isTablet && <span>{t("lib.nav")}</span>}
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
            {canTerminal && !isPhone && (
              <button
                type="button"
                className={`btn ghost nowrap term-toggle ${terminalOpen ? "on" : ""}`}
                onClick={() => setTerminalOpen((v) => !v)}
                aria-pressed={terminalOpen}
                title={`${t("term.title")} (${TERMINAL_SHORTCUT})`}
              >
                <TerminalIcon size={14} />
                {!isTablet && <span>{t("term.toggle")}</span>}
              </button>
            )}
          </div>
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
              {dev && (detail.context.max_tokens > 0 ? (
                <ContextPill detail={detail} open={inspector} onToggle={() => openInspector(!inspector)} />
              ) : (
                <button className={`btn ghost nowrap ${inspector ? "on" : ""}`} onClick={() => openInspector(!inspector)} aria-label={t("chat.inspector")} title={t("chat.inspectorHint")}>
                  <EyeIcon size={14} />
                  {!isTablet && <span>{t("chat.inspector")}</span>}
                </button>
              ))}
              {(canFork || canDisconnect || canRoutine || onRefreshPrefix || canShare) && (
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
                      {canDisconnect && (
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
          {dev && (acpView || project || detail.lineage.worktree || sshHostIds.length > 0) && (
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
              {sshHostIds.length > 0 && (
                <div className="sheet-row sheet-row-ssh">
                  <SshHeaderBadge hostIds={sshHostIds} />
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
