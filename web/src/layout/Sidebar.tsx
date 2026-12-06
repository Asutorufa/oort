import { useEffect, useRef, useState } from "react";
import { errorText, projects, PROJECTS_CHANGED, sessions } from "../api";
import type { Project, SessionSearchResult, SessionSummary } from "../api/types";
import { ArchiveIcon, ArrowLeftIcon, BranchIcon, MoreIcon, PencilIcon, PinIcon, PlusIcon, SearchIcon, SettingsIcon, SidebarIcon, XIcon } from "../brand/Icons";
import { OortMark } from "../brand/OortMark";
import { href, navigate } from "../hooks/useHashRoute";
import { useViewport } from "../hooks/useViewport";
import { AnimatePresence, motion, useReducedMotion, type TargetAndTransition } from "motion/react";
import { Popover } from "../components/ui";
import { useT, type Key } from "../i18n";
import { COMMAND_PALETTE_SHORTCUT, SETTINGS_SHORTCUT } from "../lib/shortcuts";
import { backdrop, fade, spring, unfold } from "../lib/motion";
import { ConfirmModal } from "../components/common";
import { useToast } from "../components/common/Toast";
import { copyConversationMarkdown, exportFileStem } from "../components/chat/ExportDialog";
import { deleteDraft, useDraftKeys } from "../lib/drafts";
import { setUnread, useUnread } from "../lib/unread";

/** Expanded width and the width of the icon rail it collapses to (px). */
const SIDEBAR_WIDTH = 256;
const RAIL_WIDTH = 56;
const SHOWN: TargetAndTransition = { opacity: 1, visibility: "visible" };
const HIDDEN: TargetAndTransition = { opacity: 0, transitionEnd: { visibility: "hidden" } };

function group(ms: number): Key {
  const d = new Date(ms);
  const today = new Date();
  const days = Math.floor((new Date(today.toDateString()).getTime() - new Date(d.toDateString()).getTime()) / 86400000);
  return days <= 0 ? "sidebar.today" : days === 1 ? "sidebar.yesterday" : days < 7 ? "sidebar.last7" : "sidebar.older";
}

/** Collapsible left sidebar: brand, new chat, conversations and the way into settings. */
export function Sidebar({
  selected,
  items,
  onChanged,
  onOpenSettings,
  onOpenPalette,
  mobileOpen = false,
  onCloseMobile,
  autoCollapse = false,
}: {
  selected: string | null;
  items: SessionSummary[];
  onChanged: () => void;
  onOpenSettings: () => void;
  onOpenPalette?: () => void;
  /** On phone viewports (<= 767px), controls the slide-over drawer visibility. */
  mobileOpen?: boolean;
  onCloseMobile?: () => void;
  /** On tablet viewports (768px–1100px), auto-collapses the sidebar to the 56px rail when a side pane opens. */
  autoCollapse?: boolean;
}) {
  const t = useT();
  const toast = useToast();
  const { isPhone } = useViewport();
  const drafted = useDraftKeys();
  const unread = useUnread();
  const reduced = useReducedMotion();
  const move = reduced ? { duration: 0 } : unfold;
  const [query, setQuery] = useState("");
  const [collapsed, setCollapsed] = useState(() => localStorage.getItem("oort.sidebar") === "collapsed");
  const prevAutoCollapse = useRef(false);
  const [menu, setMenu] = useState<string | null>(null);
  const moreRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const menuAnchor = useRef<HTMLButtonElement | null>(null);
  const menuItem = menu ? items.find((x) => x.id === menu) : undefined;
  const [renaming, setRenaming] = useState<string | null>(null);
  const [title, setTitle] = useState("");
  const renameFrom = useRef("");
  const [confirm, setConfirm] = useState<SessionSummary | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [searchHits, setSearchHits] = useState<SessionSearchResult[] | null>(null);
  const [inArchive, setInArchive] = useState(false);
  const [confirmArchived, setConfirmArchived] = useState(false);
  const [groupMode, setGroupMode] = useState<"project" | "recent">(() =>
    localStorage.getItem("oort.sidebar.groupMode") === "project" ? "project" : "recent",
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
  const setMode = (next: "project" | "recent") => {
    setGroupMode(next);
    localStorage.setItem("oort.sidebar.groupMode", next);
  };
  const archivedItems = items.filter((s) => s.archived);
  const listed = inArchive ? archivedItems : items.filter((s) => !s.archived);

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
  }, [query]);

  // Auto-collapse to the 56px rail on tablet when a right-hand pane opens, without overwriting the user's saved preference.
  useEffect(() => {
    if (autoCollapse && !prevAutoCollapse.current) {
      setCollapsed(true);
    }
    prevAutoCollapse.current = autoCollapse;
  }, [autoCollapse]);

  const toggleCollapsed = (next: boolean) => {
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
      for (const s of archivedItems) await drop(s.id);
    } catch (e) {
      setError(errorText(e));
    }
    // Even after a failure: some may be gone.
    onChanged();
  };

  let lastGroup = "";
  const needle = query.trim().toLowerCase();
  const byId = new Map(items.map((s) => [s.id, s]));
  const shown: (SessionSummary & { snippet?: string })[] = !needle
    ? listed
    : searchHits
      ? // The list is newer than the hits: a chat may have been archived or restored since.
        searchHits.filter((s) => (byId.get(s.id) ?? s).archived === inArchive).map((s) => ({ ...s, ...byId.get(s.id) }))
      : listed.filter((s) => (s.title || t("common.untitled")).toLowerCase().includes(needle));

  const panelContent = (
    <>
      <div className="sb-top">
        <a
          className="brand"
          href={href("chat")}
          title="Oort"
          onClick={() => isPhone && onCloseMobile?.()}
        >
          <OortMark size={20} />
          <span>Oort</span>
        </a>
        {isPhone ? (
          <button
            type="button"
            className="sb-icon sb-toggle"
            onClick={() => onCloseMobile?.()}
            aria-label={t("common.close")}
            title={t("common.close")}
          >
            <XIcon size={16} />
          </button>
        ) : (
          <button className="sb-icon sb-toggle" onClick={() => toggleCollapsed(true)} aria-label={t("sidebar.collapse")} title={t("sidebar.collapse")}>
            <SidebarIcon size={16} />
          </button>
        )}
      </div>
      <div className="sb-actions">
        <a
          className="new-chat"
          href={href("chat", "new")}
          title={t("sidebar.newChat")}
          onClick={() => isPhone && onCloseMobile?.()}
        >
          <PlusIcon size={16} />
          <span>{t("sidebar.newChat")}</span>
        </a>
      </div>

      <nav className="conversations" aria-label={t("sidebar.conversations")}>
        {items.length > 0 && (
          <div className="sb-search">
            <SearchIcon size={14} />
            <input value={query} placeholder={t("sidebar.search")} aria-label={t("sidebar.search")} onChange={(e) => setQuery(e.target.value)} />
            {onOpenPalette && !query && !isPhone && (
              <button
                type="button"
                className="sb-cmdk-btn"
                onClick={onOpenPalette}
                title={t("cmdk.trigger", { shortcut: COMMAND_PALETTE_SHORTCUT })}
                aria-label={t("cmdk.title")}
              >
                <kbd className="sb-shortcut">{COMMAND_PALETTE_SHORTCUT}</kbd>
              </button>
            )}
          </div>
        )}
        {!inArchive && !needle && projectItems.length > 0 && (
          <div className="sb-group-toggle" role="tablist" aria-label={t("nav.projects")}>
            <button
              type="button"
              role="tab"
              aria-selected={groupMode === "project"}
              className={groupMode === "project" ? "active" : ""}
              onClick={() => setMode("project")}
            >
              {t("projects.sidebarByProject")}
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={groupMode === "recent"}
              className={groupMode === "recent" ? "active" : ""}
              onClick={() => setMode("recent")}
            >
              {t("projects.sidebarRecent")}
            </button>
          </div>
        )}
        {inArchive && (
          <div className="sb-archive-head">
            <span>{t("sidebar.archivedTitle")}</span>
            {archivedItems.length > 0 && (
              <button type="button" onClick={() => setConfirmArchived(true)}>
                {t("sidebar.deleteArchived")}
              </button>
            )}
          </div>
        )}
        {(() => {
          const byProject = !inArchive && !needle && groupMode === "project" && projectItems.length > 0;
          const ordered = byProject
            ? [
                ...projectItems.flatMap((p) =>
                  shown.filter((s) => s.lineage.project_id === p.id),
                ),
                ...shown.filter(
                  (s) => !s.lineage.project_id || !projectItems.some((p) => p.id === s.lineage.project_id),
                ),
              ]
            : shown;
          const projectMap = new Map(projectItems.map((p) => [p.id, p]));
          let lastProjGroup = "__init__";
          return ordered.map((s) => {
            let header = null;
            if (byProject) {
              const pid = s.lineage.project_id && projectMap.has(s.lineage.project_id) ? s.lineage.project_id : "__standalone__";
              if (pid !== lastProjGroup) {
                lastProjGroup = pid;
                const proj = pid !== "__standalone__" ? projectMap.get(pid) : null;
                if (proj) {
                  const hasActive = ordered.some((x) => x.lineage.project_id === proj.id && x.id === selected);
                  header = (
                    <div className="sb-proj-head">
                      <span className={`sb-proj-name ${hasActive ? "has-active" : ""}`}>
                        <span className="sb-proj-dot" />
                        <span className="truncate">{proj.name}</span>
                      </span>
                      <span className="sb-proj-roots">
                        {t("projects.rootCount", { count: proj.roots.length })}
                      </span>
                    </div>
                  );
                } else {
                  header = <div className="conv-group">{t("projects.sidebarStandalone")}</div>;
                }
              }
            } else {
              // Search results are ordered by relevance, and the archive by date: no pinned group there.
              const g: Key = s.pinned && !needle && !inArchive ? "sidebar.pinned" : group(s.updated_at);
              header = g !== lastGroup ? ((lastGroup = g), <div className="conv-group">{t(g)}</div>) : null;
            }
            return (
            <div key={s.id}>
              {header}
              <div
                className={`conv ${s.id === selected ? "active" : ""} ${unread.has(s.id) ? "unread" : ""}`}
                onClick={() => {
                  navigate("chat", s.id);
                  if (isPhone) onCloseMobile?.();
                }}
                title={s.title || t("common.untitled")}
              >
                {s.id === selected && <motion.span layoutId="sidebar-conv-active" className="nav-highlight" transition={spring} />}
                {s.failed ? <span className="dot error" title={t("sidebar.failed")} /> : s.status === "running" ? <span className="pulse" /> : s.status === "needs_approval" ? <span className="dot warn" title={t("status.needsApproval")} /> : unread.has(s.id) ? <span className="dot info" role="img" aria-label={t("sidebar.unread")} title={t("sidebar.unread")} /> : null}
                {renaming === s.id ? (
                  <input
                    autoFocus
                    className="conv-rename"
                    value={title}
                    onClick={(e) => e.stopPropagation()}
                    onChange={(e) => setTitle(e.target.value)}
                    onBlur={(e) => rename(s.id, e.currentTarget.value)}
                    onKeyDown={(e) => {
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
                    {s.snippet && <span className="conv-snippet">{s.snippet}</span>}
                    {s.lineage?.worktree && !s.snippet && (
                      <span className="conv-worktree mono" title={t("wt.sidebarTitle", { branch: s.lineage.worktree.branch })}>
                        <BranchIcon size={10} />
                        <span>{s.lineage.worktree.branch}</span>
                      </span>
                    )}
                  </span>
                )}
                {s.provider === "acp" && renaming !== s.id && (
                  <span className="conv-acp-badge" title={t("acp.badge", { name: s.model })}>
                    ACP
                  </span>
                )}
                {(s.branch_count ?? 1) > 1 && renaming !== s.id && (
                  <span
                    className="conv-branch-badge"
                    title={t("branch.countTooltip", { count: s.branch_count ?? 1 })}
                  >
                    <BranchIcon size={11} />
                    <span>{s.branch_count}</span>
                  </span>
                )}
                {s.pinned && !inArchive && renaming !== s.id && (
                  <span className="conv-pin" role="img" aria-label={t("sidebar.pinned")} title={t("sidebar.pinned")}>
                    <PinIcon size={12} />
                  </span>
                )}
                {s.id !== selected && drafted.has(s.id) && (
                  <span className="conv-draft" role="img" aria-label={t("sidebar.draft")} title={t("sidebar.draft")}>
                    <PencilIcon size={12} />
                  </span>
                )}
                <button
                  ref={(el) => {
                    moreRefs.current[s.id] = el;
                  }}
                  className={`conv-more ${menu === s.id ? "open" : ""}`}
                  aria-label={t("sidebar.menu")}
                  onClick={(e) => {
                    e.stopPropagation();
                    menuAnchor.current = moreRefs.current[s.id] ?? null;
                    setMenu(menu === s.id ? null : s.id);
                  }}
                >
                  <MoreIcon />
                </button>
              </div>
            </div>
          );
        });
        })()}
        {shown.length === 0 && (
          <div className="conv-empty">{needle ? t("sidebar.noMatch") : inArchive ? t("sidebar.noArchived") : t("sidebar.empty")}</div>
        )}
        {error && (
          <div className="conv-empty error-text" onClick={() => setError(null)}>
            {error}
          </div>
        )}
      </nav>

      <div className="sb-bottom">
        {(inArchive || archivedItems.length > 0) && (
          <button type="button" className="sb-settings" aria-pressed={inArchive} onClick={() => setInArchive(!inArchive)}>
            {inArchive ? <ArrowLeftIcon size={16} /> : <ArchiveIcon size={16} />}
            <span className="sb-settings-label">{inArchive ? t("sidebar.backToChats") : t("sidebar.archived", { count: archivedItems.length })}</span>
          </button>
        )}
        <button
          className="sb-settings"
          onClick={() => {
            if (isPhone) onCloseMobile?.();
            onOpenSettings();
          }}
          title={t("settings.openHint", { shortcut: SETTINGS_SHORTCUT })}
          aria-label={t("settings.title")}
        >
          <SettingsIcon size={16} />
          <span className="sb-settings-label">{t("settings.title")}</span>
          {!isPhone && <kbd className="sb-shortcut">{SETTINGS_SHORTCUT}</kbd>}
        </button>
      </div>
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
            body={<p>{t("sidebar.deleteArchivedBody", { count: archivedItems.length })}</p>}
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
              variants={backdrop}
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
                transition={reduced ? { duration: 0 } : spring}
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
          <button className="sb-icon sb-expand" onClick={() => toggleCollapsed(false)} aria-label={t("sidebar.expand")} title={t("sidebar.expand")}>
            <span className="sb-mark">
              <OortMark size={20} />
            </span>
            <span className="sb-expand-icon">
              <SidebarIcon size={16} />
            </span>
          </button>
        </div>
        <div className="sb-actions">
          <a className="sb-icon" href={href("chat", "new")} title={t("sidebar.newChat")} aria-label={t("sidebar.newChat")}>
            <PlusIcon size={16} />
          </a>
          {onOpenPalette && (
            <button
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
          <button className="sb-icon" onClick={onOpenSettings} title={t("settings.openHint", { shortcut: SETTINGS_SHORTCUT })} aria-label={t("settings.title")}>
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
