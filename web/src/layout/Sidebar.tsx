import { Fragment, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { errorText, projects, PROJECTS_CHANGED, sessions } from "../api";
import type { Project, SessionSearchResult, SessionSummary } from "../api/types";
import {
  BranchIcon,
  ChevronRightIcon,
  ChatBubbleIcon,
  DashboardIcon,
  LayersIcon,
  MoreIcon,
  PencilIcon,
  PinIcon,
  EyeOffIcon,
  PlusIcon,
  SearchIcon,
  SettingsIcon,
  SidebarIcon,
} from "../brand/Icons";
import { OortMark } from "../brand/OortMark";
import { href, navigate } from "../hooks/useHashRoute";
import { allArchivedIds, type SidebarSessions } from "../hooks/useSidebarSessions";
import { useViewport } from "../hooks/useViewport";
import { AnimatePresence, motion, Reorder, useReducedMotion, type TargetAndTransition } from "motion/react";
import { Collapse, Popover } from "../components/ui";
import { useT } from "../i18n";
import { NotificationsBell } from "../components/notifications/Triggers";
import { COMMAND_PALETTE_SHORTCUT, NEW_CHAT_SHORTCUT, SETTINGS_SHORTCUT } from "../lib/shortcuts";
import { sideOfSelected, slidePane } from "../lib/paneSlide";
import { collapse, fade, glide, instantCollapse, sheetBackdrop, sheetMove, unfold } from "../lib/motion";
import { ConfirmModal } from "../components/common";
import { useStickerExcerpt } from "../components/stickers/store";
import { useToast } from "../components/common/Toast";
import { copyConversationMarkdown, exportFileStem } from "../components/chat/ExportDialog";
import { ShareMenuItem } from "../components/share/ShareButtons";
import { deleteDraft, useDraftKeys } from "../lib/drafts";
import { AutomationIcon } from "../components/chat/automation/cards";
import { setUnread, useUnread } from "../lib/unread";
import {
  buildProjectGroups,
  buildRecentGroups,
  COLLAPSED_GROUPS_KEY,
  formatCompactAge,
  isGroupCollapsed,
  isScheduledSession,
  loadCollapsedGroups,
  moreCount,
  type SidebarGroup,
} from "./sidebarModel";
import { ProjectReorderItem } from "./ProjectReorderItem";
import { EverydayNav, EverydayRail } from "./EverydayNav";
import { SidebarFooter } from "./SidebarFooter";
import { SidebarHeader } from "./SidebarHeader";
import { BotAvatar } from "../components/everyday/BotAvatar";
import { botName } from "../lib/bots";
import { switchUiMode, useSimplified, useUiMode } from "../lib/uiMode";
import { SwapIcon } from "../brand/AppIcons";
import type { MainView } from "../hooks/useHashRoute";
import { useProjectReorder } from "./useProjectReorder";

/** Expanded width and the width of the icon rail it collapses to (px). */
const SIDEBAR_WIDTH = 256;
const RAIL_WIDTH = 56;
const SHOWN: TargetAndTransition = { opacity: 1, visibility: "visible" };
const HIDDEN: TargetAndTransition = { opacity: 0, transitionEnd: { visibility: "hidden" } };
/** What the mode switch or a handoff says about a chat, when there is something to say. */
const BADGE_TEXT = { plan: "plan.plan", handed_off: "handoff.badge.handedOff", active: "handoff.badge.active", returned: "handoff.badge.returned" } as const;
const sessionBadge = (s: SessionSummary): keyof typeof BADGE_TEXT | null => {
  const status = s.lineage?.handoff_status;
  if (status === "handed_off") return status;
  if (s.session_mode === "plan") return "plan";
  // Only the side that was given the task: the other one simply goes on.
  return status && s.lineage?.handoff_from_session_id ? status : null;
};
const APP_VERSION = typeof __OORT_VERSION__ === "string" ? __OORT_VERSION__ : "0.1.0";

const NO_SESSIONS: SessionSummary[] = [];

type SidebarSession = SessionSummary & { snippet?: string };

/** Collapsible left sidebar: brand and search, new chat, grouped conversations, and utilities. */
export function Sidebar({
  selected,
  privateActive = false,
  list,
  onOpenSettings,
  onOpenPalette,
  mobileOpen = false,
  onCloseMobile,
  autoCollapse = false,
  missionActive = false,
  activeView = null,
}: {
  selected: string | null;
  /** The private chat (#278) is shown; it is in no list. */
  privateActive?: boolean;
  list: SidebarSessions;
  onOpenSettings: () => void;
  onOpenPalette?: () => void;
  /** On phone viewports (<= 767px), controls the slide-over drawer visibility. */
  mobileOpen?: boolean;
  onCloseMobile?: () => void;
  /** On tablet viewports (768px–1100px), auto-collapses the sidebar to the 56px rail when a side pane opens. */
  autoCollapse?: boolean;
  /** Mission Control (#199) is the open view. */
  missionActive?: boolean;
  /** The main view replacing the chat, if any (Everyday navigation, #255). */
  activeView?: MainView | "memories" | "schedules" | null;
}) {
  const { groupMode, inArchive, showArchive, archivedTotal } = list;
  const items = list.items ?? NO_SESSIONS;
  const t = useT();
  const excerpt = useStickerExcerpt();
  const toast = useToast();
  const { isPhone } = useViewport();
  const drafted = useDraftKeys();
  const unread = useUnread();
  // Everyday Mode (#255): simple destinations instead of Mission Control and project groups.
  const everyday = useSimplified();
  // The saved mode, not `useSimplified`: Everyday + Advanced is still Everyday.
  const savedEveryday = useUiMode().mode === "everyday";
  const everydayActive = activeView ?? "chat";
  const reduced = useReducedMotion();
  const listRef = useRef<HTMLElement>(null);
  const modesRef = useRef<HTMLDivElement>(null);
  /** By project or recent: the lists slide past each other, like the pill between their tabs. */
  const showMode = (next: typeof groupMode) => {
    if (next === groupMode) return;
    slidePane({ pane: () => listRef.current, side: sideOfSelected(modesRef), change: () => list.setGroupMode(next) });
  };
  /** The archive comes up from its button below the list; back, the chats come down again. */
  const chatsScroll = useRef(0);
  const toggleArchive = () => {
    const show = !inArchive;
    void showArchive(show, (change) => {
      if (show) chatsScroll.current = listRef.current?.scrollTop ?? 0;
      slidePane({ pane: () => listRef.current, side: () => (show ? "below" : "above"), change });
    });
  };
  useLayoutEffect(() => {
    if (listRef.current) listRef.current.scrollTop = inArchive ? 0 : chatsScroll.current;
  }, [inArchive]);
  const move = reduced ? { duration: 0 } : unfold;
  const [query, setQuery] = useState("");
  const [collapsed, setCollapsed] = useState(() => localStorage.getItem("oort.sidebar") === "collapsed");
  const collapsedRef = useRef(collapsed);
  collapsedRef.current = collapsed;
  const prevAutoCollapse = useRef(false);
  const collapsedBeforeAuto = useRef<boolean | null>(null);
  const [menu, setMenu] = useState<string | null>(null);
  const moreRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const menuAnchor = useRef<HTMLButtonElement | null>(null);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [title, setTitle] = useState("");
  const renameFrom = useRef("");
  const [confirm, setConfirm] = useState<SessionSummary | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [searchHits, setSearchHits] = useState<SessionSearchResult[] | null>(null);
  // Hits outside the loaded list only change by searching again.
  const [searchRound, setSearchRound] = useState(0);
  const [confirmArchived, setConfirmArchived] = useState(false);
  const [collapsedGroups, setCollapsedGroups] = useState<Record<string, boolean>>(() =>
    loadCollapsedGroups(localStorage.getItem(COLLAPSED_GROUPS_KEY)),
  );
  const [projectItems, setProjectItems] = useState<Project[]>([]);

  useEffect(() => {
    const load = () => {
      projects.list().then(setProjectItems, () => {});
    };
    load();
    window.addEventListener(PROJECTS_CHANGED, load);
    return () => window.removeEventListener(PROJECTS_CHANGED, load);
  }, []);

  const onChanged = () => {
    void list.reload();
    setSearchRound((n) => n + 1);
  };

  const toggleGroup = (groupId: string, nextCollapsed: boolean) => {
    setCollapsedGroups((prev) => {
      const next = { ...prev, [groupId]: nextCollapsed };
      try {
        localStorage.setItem(COLLAPSED_GROUPS_KEY, JSON.stringify(next));
      } catch {
        // Ignore quota / privacy mode storage errors.
      }
      return next;
    });
  };

  const listed = items.filter((s) => s.archived === inArchive);

  useEffect(() => {
    const q = query.trim();
    if (!q) {
      setSearchHits(null);
      return;
    }
    let active = true;
    const timer = window.setTimeout(() => {
      sessions
        .search(q)
        .then((res) => {
          if (active) setSearchHits(res);
        })
        .catch(() => {
          if (active) setSearchHits(null);
        });
    }, 180);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [query, searchRound]);

  // Auto-collapse to the 56px rail on tablet when a right-hand pane opens, or on desktop when
  // Workspace is maximized, without overwriting the user's saved preference.
  useEffect(() => {
    if (autoCollapse && !prevAutoCollapse.current) {
      collapsedBeforeAuto.current = collapsedRef.current;
      setCollapsed(true);
    } else if (!autoCollapse && prevAutoCollapse.current && collapsedBeforeAuto.current !== null) {
      if (!collapsedBeforeAuto.current) setCollapsed(false);
      collapsedBeforeAuto.current = null;
    }
    prevAutoCollapse.current = autoCollapse;
  }, [autoCollapse]);

  const toggleCollapsed = (next: boolean) => {
    collapsedBeforeAuto.current = null;
    setCollapsed(next);
    localStorage.setItem("oort.sidebar", next ? "collapsed" : "open");
  };

  const rename = async (id: string, value: string) => {
    if (renaming !== id) return;
    setRenaming(null);
    // An untouched name is not a rename: it would pin the title (or undo a newly generated one).
    if (value === renameFrom.current) return;
    try {
      await sessions.patch(id, { title: value });
      onChanged();
    } catch (e) {
      setError(errorText(e));
    }
  };
  const regenerate = async (id: string) => {
    try {
      await sessions.regenerateTitle(id);
      onChanged();
    } catch (e) {
      setError(errorText(e));
    }
  };
  const organize = async (id: string, change: { pinned?: boolean; archived?: boolean }) => {
    try {
      await sessions.patch(id, change);
      onChanged();
    } catch (e) {
      setError(errorText(e));
    }
  };
  const drop = async (id: string) => {
    await sessions.remove(id);
    deleteDraft(id);
    setUnread(id, false);
    if (id === selected) navigate("chat");
  };
  const remove = async (s: SessionSummary) => {
    setConfirm(null);
    try {
      await drop(s.id);
      onChanged();
    } catch (e) {
      setError(errorText(e));
    }
  };
  const removeArchived = async () => {
    setConfirmArchived(false);
    try {
      for (const id of await allArchivedIds()) await drop(id);
    } catch (e) {
      setError(errorText(e));
    }
    // Even after a failure: some may be gone.
    onChanged();
  };

  const needle = query.trim().toLowerCase();
  const byId = new Map(items.map((s) => [s.id, s]));
  const shown: SidebarSession[] = !needle
    ? listed
    : searchHits
      ? // The list is newer than the hits: a chat may have been archived or restored since.
        searchHits.filter((s) => (byId.get(s.id) ?? s).archived === inArchive).map((s) => ({ ...s, ...byId.get(s.id) }))
      : listed.filter((s) => (s.title || t("common.untitled")).toLowerCase().includes(needle));

  // A search hit may be outside the loaded list.
  const menuItem = menu ? (byId.get(menu) ?? shown.find((s) => s.id === menu)) : undefined;

  const renderSessionRow = (s: SidebarSession) => {
    const isSelected = s.id === selected;
    const isUnread = unread.has(s.id) || (!!s.automation?.unread && s.id !== selected);
    const isPinned = s.pinned && !inArchive;
    const isAcp = s.provider === "acp";
    const automated = s.automation?.source ?? (isScheduledSession(s) ? "schedule" : null);
    const isRenaming = renaming === s.id;
    const badge = sessionBadge(s);
    const openSession = () => {
      navigate("chat", s.id);
      if (isPhone) onCloseMobile?.();
    };

    return (
      <div
        key={s.id}
        role="button"
        data-session={s.id}
        tabIndex={isRenaming ? -1 : 0}
        aria-current={isSelected ? "page" : undefined}
        className={`conv ${isSelected ? "active" : ""} ${isUnread ? "unread" : ""} ${menu === s.id ? "menu-open" : ""}`}
        onClick={openSession}
        onKeyDown={(e) => {
          if (isRenaming) return;
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            openSession();
          }
        }}
        title={s.title || t("common.untitled")}
      >
        {/* It only moves when another row takes it over: no measuring each time the list renders. */}
        {isSelected && <motion.span layoutId={`sidebar-conv-active-${groupMode}`} layoutDependency={null} className="nav-highlight" transition={glide} />}
        {s.failed ? (
          <span className="dot error" title={t("sidebar.failed")} />
        ) : s.status === "running" ? (
          <span className="pulse" />
        ) : s.status === "needs_approval" ? (
          <span className="dot warn" title={t("status.needsApproval")} />
        ) : automated ? (
          <AutomationIcon source={automated} />
        ) : null}
        {s.bot && !isRenaming && (
          <span className="conv-bot" title={botName(s.bot)}>
            <BotAvatar bot={s.bot} size={18} />
          </span>
        )}

        {isRenaming ? (
          <input
            autoFocus
            className="conv-rename"
            value={title}
            onClick={(e) => e.stopPropagation()}
            onChange={(e) => setTitle(e.target.value)}
            onBlur={(e) => rename(s.id, e.currentTarget.value)}
            onKeyDown={(e) => {
              e.stopPropagation();
              if (e.key === "Enter") rename(s.id, e.currentTarget.value);
              if (e.key === "Escape") setRenaming(null);
            }}
          />
        ) : (
          <span className="conv-title-wrap">
            <span className="conv-title">
              <AnimatePresence mode="wait" initial={false}>
                <motion.span key={s.title} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={fade}>
                  {s.title || t("common.untitled")}
                </motion.span>
              </AnimatePresence>
            </span>
            {s.snippet && <span className="conv-snippet">{excerpt(s.snippet)}</span>}
            {s.lineage?.worktree && !s.snippet && (
              <span className="conv-worktree mono" title={t("wt.sidebarTitle", { branch: s.lineage.worktree.branch })}>
                <BranchIcon size={10} />
                <span>{s.lineage.worktree.branch}</span>
              </span>
            )}
          </span>
        )}

        {!isRenaming && (
          <span className="conv-right">
            {s.automation?.source === "trigger" && s.automation.entity_key && s.lineage.worktree && !isUnread && <span className="au-pill mono conv-issue">issue</span>}
            {isPinned ? (
              <>
                {isUnread && (
                  <span className="conv-meta">
                    <span className="conv-unread-dot" role="img" aria-label={t("sidebar.unread")} title={t("sidebar.unread")} />
                  </span>
                )}
                <span className="conv-pin" role="img" aria-label={t("sidebar.pinned")} title={t("sidebar.pinned")}>
                  <PinIcon size={13} />
                </span>
              </>
            ) : (
              <span className="conv-meta">
                {badge && <span className={`conv-badge ${badge}`}>{t(BADGE_TEXT[badge])}</span>}
                {!isSelected && drafted.has(s.id) && (
                  <span className="conv-draft" role="img" aria-label={t("sidebar.draft")} title={t("sidebar.draft")}>
                    <PencilIcon size={11} />
                  </span>
                )}
                {(s.branch_count ?? 1) > 1 && (
                  <span className="conv-branch-badge" title={t("branch.countTooltip", { count: s.branch_count ?? 1 })}>
                    <BranchIcon size={10} />
                    <span>{s.branch_count}</span>
                  </span>
                )}
                {isUnread && (
                  <span className="conv-unread-dot" role="img" aria-label={t("sidebar.unread")} title={t("sidebar.unread")} />
                )}
                {isAcp ? (
                  <span className="conv-acp-badge" title={t("acp.badge", { name: s.model })}>
                    ACP
                  </span>
                ) : automated ? null : (
                  <span className="conv-age">{formatCompactAge(s.updated_at)}</span>
                )}
              </span>
            )}
            <button
              ref={(el) => {
                moreRefs.current[s.id] = el;
              }}
              type="button"
              className={`conv-more ${menu === s.id ? "open" : ""}`}
              aria-label={t("sidebar.menu")}
              aria-haspopup="menu"
              aria-expanded={menu === s.id}
              onClick={(e) => {
                e.stopPropagation();
                menuAnchor.current = moreRefs.current[s.id] ?? null;
                setMenu(menu === s.id ? null : s.id);
              }}
              onKeyDown={(e) => e.stopPropagation()}
            >
              <MoreIcon size={15} />
            </button>
          </span>
        )}
      </div>
    );
  };

  const groups: SidebarGroup<SidebarSession>[] = needle
    ? []
    : !inArchive && groupMode === "project"
      ? buildProjectGroups(shown, projectItems, selected, list.totals)
      : buildRecentGroups(shown, selected, { allowPinned: !inArchive, totals: list.totals });
  const projectGroups = groups.filter((g) => g.kind === "project" && g.project);
  const otherGroups = groups.filter((g) => !(g.kind === "project" && g.project));
  const visibleProjectIds = projectGroups.map((g) => g.project!.id);
  const reorder = useProjectReorder({
    projectItems,
    setProjectItems,
    visibleIds: visibleProjectIds,
    onError: setError,
    // Default collapse depends on position (first group open), so pin what is shown now.
    onBeforeMove: () =>
      setCollapsedGroups((prev) => {
        const next = { ...prev };
        for (const g of projectGroups) next[g.id] = isGroupCollapsed(g, prev);
        try {
          localStorage.setItem(COLLAPSED_GROUPS_KEY, JSON.stringify(next));
        } catch {
          // Ignore quota / privacy mode storage errors.
        }
        return next;
      }),
  });

  const renderGroup = (g: SidebarGroup<SidebarSession>, handle?: ReactNode) => {
    const isCollapsed = isGroupCollapsed(g, collapsedGroups);
    const listId = `sb-group-${g.id.replace(/[^a-zA-Z0-9_-]/g, "_")}`;
    const proj = g.kind === "project" ? g.project : undefined;
    const more = moreCount(g);
    const expanded = !!list.expanded?.includes(g.id);
    return (
      <div key={g.id} className="conv-section">
        <div className="conv-group-head">
          <button
            type="button"
            className={`conv-group-btn ${g.kind === "project" ? "is-project" : ""} ${g.hasActive ? "has-active" : ""}`}
            aria-expanded={!isCollapsed}
            aria-controls={listId}
            onClick={() => toggleGroup(g.id, !isCollapsed)}
            title={proj ? t("projects.rootCount", { count: proj.roots.length }) : undefined}
            onKeyDown={proj ? (e) => reorder.onHeaderKeyDown(proj.id, e) : undefined}
          >
            <span className="conv-group-left">
              <motion.span
                className="conv-group-chev"
                aria-hidden="true"
                initial={false}
                animate={{ rotate: isCollapsed ? 0 : 90 }}
                transition={move}
              >
                <ChevronRightIcon size={13} />
              </motion.span>
              {g.kind === "project" && <span className="sb-proj-dot" />}
              <span className={g.kind === "project" ? "conv-group-proj-name" : "conv-group-label"}>
                {g.project ? g.project.name : t(g.labelKey!)}
              </span>
            </span>
            <span className="conv-group-count">{g.total}</span>
          </button>
          {handle}
        </div>
        <AnimatePresence initial={false}>
          {!isCollapsed && (
            <motion.div
              key={listId}
              id={listId}
              className="conv-group-motion"
              variants={reduced ? instantCollapse : collapse}
              initial="closed"
              animate="open"
              exit="closed"
            >
              <div className="conv-group-list">{g.items.map(renderSessionRow)}</div>
              {(more > 0 || expanded) && (
                <div className="conv-group-paging">
                  {more > 0 && (
                    <button type="button" disabled={list.loadingMore === g.id} onClick={() => void list.showMore(g.id)}>
                      {t("sidebar.showMore", { count: more })}
                    </button>
                  )}
                  {expanded && (
                    <button type="button" onClick={() => list.showLess(g.id)}>
                      {t("sidebar.showLess")}
                    </button>
                  )}
                </div>
              )}
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    );
  };


  const panelContent = (
    <>
      <SidebarHeader
        query={query}
        onQuery={setQuery}
        isPhone={isPhone}
        onCloseMobile={onCloseMobile}
        onCollapse={() => toggleCollapsed(true)}
        onOpenPalette={onOpenPalette}
      />

      <div className="sb-actions">
        <div className="sb-new-row">
          <a
            className="new-chat"
            href={href("chat", "new")}
            title={`${t("sidebar.newChat")} (${NEW_CHAT_SHORTCUT})`}
            onClick={() => isPhone && onCloseMobile?.()}
          >
            <span className="new-chat-main">
              <PlusIcon size={15} stroke={1.8} />
              <span className="new-chat-label">{t("sidebar.newChat")}</span>
            </span>
            {!isPhone && <kbd className="new-chat-shortcut">{NEW_CHAT_SHORTCUT}</kbd>}
          </a>
          <a
            className={`sb-private ${privateActive ? "active" : ""}`}
            href={href("private")}
            title={t("private.newHint")}
            aria-label={t("private.new")}
            aria-current={privateActive ? "page" : undefined}
            onClick={() => isPhone && onCloseMobile?.()}
          >
            <EyeOffIcon size={16} />
          </a>
        </div>

        {everyday ? (
          <EverydayNav active={everydayActive} onNavigate={() => isPhone && onCloseMobile?.()} />
        ) : (
          <>
            <a
              className={`sb-mission ${missionActive ? "active" : ""}`}
              href={href("mission")}
              title={t("mc.navHint")}
              aria-current={missionActive ? "page" : undefined}
              onClick={() => isPhone && onCloseMobile?.()}
            >
              <DashboardIcon size={15} />
              <span>{t("mc.nav")}</span>
            </a>
            <a
              className={`sb-mission ${activeView === "library" ? "active" : ""}`}
              href={href("library")}
              title={t("lib.nav")}
              aria-current={activeView === "library" ? "page" : undefined}
              onClick={() => isPhone && onCloseMobile?.()}
            >
              <LayersIcon size={15} />
              <span>{t("lib.nav")}</span>
            </a>
          </>
        )}

        <Collapse open={!inArchive && !needle && !everyday}>
          <div ref={modesRef} className="sb-group-toggle" role="tablist" aria-label={t("nav.projects")}>
            {(["project", "recent"] as const).map((m) => (
              <button
                key={m}
                type="button"
                role="tab"
                aria-selected={groupMode === m}
                className={groupMode === m ? "active" : ""}
                onClick={() => showMode(m)}
              >
                {groupMode === m && (
                  <motion.span
                    layoutId="sidebar-group-pill"
                    layoutDependency={null}
                    className="sb-group-pill"
                    transition={reduced ? { duration: 0 } : glide}
                  />
                )}
                <span className="sb-group-tab-label">
                  {m === "project" ? t("projects.sidebarByProject") : t("projects.sidebarRecent")}
                </span>
              </button>
            ))}
          </div>
        </Collapse>
      </div>

      <nav ref={listRef} className="conversations" aria-label={t("sidebar.conversations")}>
        {inArchive && (
          <div className="sb-archive-head">
            <span>{t("sidebar.archivedTitle")}</span>
            {archivedTotal > 0 && (
              <button type="button" onClick={() => setConfirmArchived(true)}>
                {t("sidebar.deleteArchived")}
              </button>
            )}
          </div>
        )}

        <AnimatePresence mode="wait" initial={false}>
          <motion.div
            // Not the group mode or the archive: these have a slide of their own.
            key={needle ? "search" : "chats"}
            className="conv-view"
            initial={reduced ? false : { opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={reduced ? undefined : { opacity: 0 }}
            transition={reduced ? { duration: 0 } : { duration: 0.14, ease: [0.2, 0, 0, 1] }}
          >
            {needle ? (
              <div className="conv-group-list">{shown.map(renderSessionRow)}</div>
            ) : (
              <Fragment key={inArchive ? "archive" : "chats"}>
                {projectGroups.length > 0 && (
                  <Reorder.Group
                    as="div"
                    axis="y"
                    className="conv-reorder"
                    values={visibleProjectIds}
                    onReorder={reorder.preview}
                  >
                    {projectGroups.map((g) => (
                      <ProjectReorderItem
                        key={g.id}
                        projectId={g.project!.id}
                        label={t("projects.sidebarReorderHint")}
                        onDragStart={reorder.begin}
                        onDragEnd={reorder.commit}
                      >
                        {(handle) => renderGroup(g, handle)}
                      </ProjectReorderItem>
                    ))}
                  </Reorder.Group>
                )}
                {otherGroups.map((g) => renderGroup(g))}
              </Fragment>
            )}

            {shown.length === 0 && (needle || list.loaded) && (
              <div className="conv-empty">{needle ? t("sidebar.noMatch") : inArchive ? t("sidebar.noArchived") : t("sidebar.empty")}</div>
            )}
          </motion.div>
        </AnimatePresence>
        {error && (
          <div className="conv-empty error-text" onClick={() => setError(null)}>
            {error}
          </div>
        )}
      </nav>

      <SidebarFooter
        connected={!list.error}
        version={APP_VERSION}
        inArchive={inArchive}
        archivedCount={archivedTotal}
        onToggleArchive={toggleArchive}
        onOpenSettings={() => {
          if (isPhone) onCloseMobile?.();
          onOpenSettings();
        }}
        settingsHint={t("settings.openHint", { shortcut: SETTINGS_SHORTCUT })}
      />
    </>
  );

  const overlays = (
    <>
      {/* Conversation menu in a portal: the scrolling list can't clip it. */}
      <Popover anchor={menuAnchor} open={!!menuItem} onClose={() => setMenu(null)} align="end" className="menu-pop conv-menu" role="menu">
        {menuItem && (
          <div className="menu-list">
            {!menuItem.archived && (
              <button
                role="menuitem"
                className="menu-item"
                onClick={() => {
                  setMenu(null);
                  void organize(menuItem.id, { pinned: !menuItem.pinned });
                }}
              >
                {menuItem.pinned ? t("sidebar.unpin") : t("sidebar.pin")}
              </button>
            )}
            <button
              role="menuitem"
              className="menu-item"
              onClick={() => {
                setMenu(null);
                void organize(menuItem.id, { archived: !menuItem.archived });
              }}
            >
              {menuItem.archived ? t("sidebar.unarchive") : t("sidebar.archive")}
            </button>
            <button
              role="menuitem"
              className="menu-item"
              onClick={() => {
                setMenu(null);
                setTitle(menuItem.title);
                renameFrom.current = menuItem.title;
                setRenaming(menuItem.id);
              }}
            >
              {t("sidebar.rename")}
            </button>
            {menuItem.message_count > 0 && (
              <button
                role="menuitem"
                className="menu-item"
                onClick={() => {
                  setMenu(null);
                  regenerate(menuItem.id);
                }}
              >
                {t("sidebar.regenerateTitle")}
              </button>
            )}
            {menuItem.message_count > 0 && <ShareMenuItem sessionId={menuItem.id} title={menuItem.title} accent={menuItem.bot?.accent} onPick={() => setMenu(null)} />}
            <a role="menuitem" className="menu-item" href={sessions.exportUrl(menuItem.id, { format: "md" })} download={`${exportFileStem(menuItem.title)}.md`} onClick={() => setMenu(null)}>
              {t("sidebar.exportMd")}
            </a>
            <a role="menuitem" className="menu-item" href={sessions.exportUrl(menuItem.id)} download={`${exportFileStem(menuItem.title)}.json`} onClick={() => setMenu(null)}>
              {t("sidebar.exportJson")}
            </a>
            <button
              role="menuitem"
              className="menu-item"
              onClick={() => {
                setMenu(null);
                void copyConversationMarkdown(menuItem.id, toast, t);
              }}
            >
              {t("sidebar.copyMd")}
            </button>
            <button
              role="menuitem"
              className="menu-item danger-item"
              onClick={() => {
                setMenu(null);
                setConfirm(menuItem);
              }}
            >
              {t("common.delete")}
            </button>
          </div>
        )}
      </Popover>

      <AnimatePresence>
        {confirmArchived && (
          <ConfirmModal
            key="confirm-archived"
            title={t("sidebar.deleteArchivedTitle")}
            body={<p>{t("sidebar.deleteArchivedBody", { count: archivedTotal })}</p>}
            cancelLabel={t("common.keep")}
            confirmLabel={t("common.deleteConfirm")}
            onConfirm={() => void removeArchived()}
            onClose={() => setConfirmArchived(false)}
          />
        )}
        {confirm && (
          <ConfirmModal
            key="confirm"
            title={t("sidebar.deleteTitle")}
            body={<p>{t("sidebar.deleteBody", { title: confirm.title || t("common.untitled") })}</p>}
            cancelLabel={t("common.keep")}
            confirmLabel={t("common.deleteConfirm")}
            onConfirm={() => remove(confirm)}
            onClose={() => setConfirm(null)}
          />
        )}
      </AnimatePresence>
    </>
  );

  if (isPhone) {
    return (
      <>
        <AnimatePresence>
          {mobileOpen && (
            <motion.div
              key="sb-mobile-backdrop"
              className="sb-mobile-backdrop"
              variants={sheetBackdrop}
              initial="hidden"
              animate="shown"
              exit="exit"
              onClick={() => onCloseMobile?.()}
            >
              <motion.aside
                key="sb-mobile-drawer"
                className="sidebar mobile-drawer"
                role="dialog"
                aria-modal="true"
                aria-label={t("sidebar.conversations")}
                initial={{ x: "-100%" }}
                animate={{ x: 0 }}
                exit={{ x: "-100%" }}
                transition={reduced ? { duration: 0 } : sheetMove}
                onClick={(e) => e.stopPropagation()}
              >
                <div className="sb-panel">{panelContent}</div>
              </motion.aside>
            </motion.div>
          )}
        </AnimatePresence>
        {overlays}
      </>
    );
  }

  return (
    <motion.aside className="sidebar" initial={false} animate={{ width: collapsed ? RAIL_WIDTH : SIDEBAR_WIDTH }} transition={move}>
      {/* Both layers keep a fixed width, so nothing rewraps while the frame between them moves. */}
      <motion.div className="sb-rail" inert={!collapsed} initial={false} animate={collapsed ? SHOWN : HIDDEN} transition={move}>
        {/* The mark doubles as the expand button, so the header stays one 48px row. */}
        <div className="sb-top">
          <button
            type="button"
            className="sb-icon sb-expand"
            onClick={() => toggleCollapsed(false)}
            aria-label={t("sidebar.expand")}
            title={t("sidebar.expand")}
          >
            <span className="sb-mark">
              <OortMark size={20} />
            </span>
            <span className="sb-expand-icon">
              <SidebarIcon size={16} />
            </span>
          </button>
        </div>
        <div className="sb-actions">
          <a
            className="sb-icon sb-rail-new"
            href={href("chat", "new")}
            title={`${t("sidebar.newChat")} (${NEW_CHAT_SHORTCUT})`}
            aria-label={t("sidebar.newChat")}
          >
            <PlusIcon size={16} stroke={1.8} />
          </a>
          <a className={`sb-icon ${privateActive ? "active" : ""}`} href={href("private")} title={t("private.newHint")} aria-label={t("private.new")} aria-current={privateActive ? "page" : undefined}>
            <EyeOffIcon size={16} />
          </a>
          {everyday ? (
            <EverydayRail active={everydayActive} selected={selected} />
          ) : (
            <>
              <a
                className={`sb-icon ${missionActive || privateActive ? "" : "active"}`}
                href={href("chat", selected)}
                title={t("mc.chat")}
                aria-label={t("mc.chat")}
                aria-current={missionActive || privateActive ? undefined : "page"}
              >
                <ChatBubbleIcon size={16} />
              </a>
              <a
                className={`sb-icon ${missionActive ? "active" : ""}`}
                href={href("mission")}
                title={t("mc.nav")}
                aria-label={t("mc.nav")}
                aria-current={missionActive ? "page" : undefined}
              >
                <DashboardIcon size={16} />
              </a>
              <a
                className={`sb-icon ${activeView === "library" ? "active" : ""}`}
                href={href("library")}
                title={t("lib.nav")}
                aria-label={t("lib.nav")}
                aria-current={activeView === "library" ? "page" : undefined}
              >
                <LayersIcon size={16} />
              </a>
            </>
          )}
          {onOpenPalette && (
            <button
              type="button"
              className="sb-icon"
              onClick={onOpenPalette}
              title={t("cmdk.trigger", { shortcut: COMMAND_PALETTE_SHORTCUT })}
              aria-label={t("cmdk.title")}
            >
              <SearchIcon size={16} />
            </button>
          )}
        </div>
        <span className="spacer" />
        <div className="sb-bottom">
          <NotificationsBell />
          <button
            type="button"
            className="sb-icon"
            onClick={() => switchUiMode(savedEveryday ? "workbench" : "everyday")}
            title={t(savedEveryday ? "everyday.switchToWorkbench" : "everyday.switchToEveryday")}
            aria-label={t(savedEveryday ? "everyday.switchToWorkbench" : "everyday.switchToEveryday")}
          >
            <SwapIcon size={16} />
          </button>
          <button
            type="button"
            className="sb-icon"
            onClick={onOpenSettings}
            title={t("settings.openHint", { shortcut: SETTINGS_SHORTCUT })}
            aria-label={t("settings.title")}
          >
            <SettingsIcon size={16} />
          </button>
        </div>
      </motion.div>
      <motion.div className="sb-panel" inert={collapsed} initial={false} animate={collapsed ? HIDDEN : SHOWN} transition={move}>
        {panelContent}
      </motion.div>
      {overlays}
    </motion.aside>
  );
}
