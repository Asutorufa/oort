import { useEffect, useRef, useState } from "react";
import { errorText, sessions } from "../api";
import type { SessionSearchResult, SessionSummary } from "../api/types";
import { ArchiveIcon, ArrowLeftIcon, MoreIcon, PencilIcon, PinIcon, PlusIcon, SearchIcon, SettingsIcon, SidebarIcon } from "../brand/Icons";
import { OortMark } from "../brand/OortMark";
import { href, navigate } from "../hooks/useHashRoute";
import { AnimatePresence, motion, useReducedMotion, type TargetAndTransition } from "motion/react";
import { Popover } from "../components/ui";
import { useT, type Key } from "../i18n";
import { COMMAND_PALETTE_SHORTCUT, SETTINGS_SHORTCUT } from "../lib/shortcuts";
import { fade, spring, unfold } from "../lib/motion";
import { Modal } from "../components/common";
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
}: {
  selected: string | null;
  items: SessionSummary[];
  onChanged: () => void;
  onOpenSettings: () => void;
  onOpenPalette?: () => void;
}) {
  const t = useT();
  const drafted = useDraftKeys();
  const unread = useUnread();
  const reduced = useReducedMotion();
  const move = reduced ? { duration: 0 } : unfold;
  const [query, setQuery] = useState("");
  const [collapsed, setCollapsed] = useState(() => localStorage.getItem("oort.sidebar") === "collapsed");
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

  useEffect(() => localStorage.setItem("oort.sidebar", collapsed ? "collapsed" : "open"), [collapsed]);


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
  return (
    <motion.aside className="sidebar" initial={false} animate={{ width: collapsed ? RAIL_WIDTH : SIDEBAR_WIDTH }} transition={move}>
      {/* Both layers keep a fixed width, so nothing rewraps while the frame between them moves. */}
      <motion.div className="sb-rail" inert={!collapsed} initial={false} animate={collapsed ? SHOWN : HIDDEN} transition={move}>
        {/* The mark doubles as the expand button, so the header stays one 48px row. */}
        <div className="sb-top">
          <button className="sb-icon sb-expand" onClick={() => setCollapsed(false)} aria-label={t("sidebar.expand")} title={t("sidebar.expand")}>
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
      <div className="sb-top">
        <a className="brand" href={href("chat")} title="Oort">
          <OortMark size={20} />
          <span>Oort</span>
        </a>
        <button className="sb-icon sb-toggle" onClick={() => setCollapsed(true)} aria-label={t("sidebar.collapse")} title={t("sidebar.collapse")}>
          <SidebarIcon size={16} />
        </button>
      </div>
      <div className="sb-actions">
        <a className="new-chat" href={href("chat", "new")} title={t("sidebar.newChat")}>
          <PlusIcon size={16} />
          <span>{t("sidebar.newChat")}</span>
        </a>
      </div>

      <nav className="conversations" aria-label={t("sidebar.conversations")}>
        {items.length > 0 && (
          <div className="sb-search">
            <SearchIcon size={14} />
            <input value={query} placeholder={t("sidebar.search")} aria-label={t("sidebar.search")} onChange={(e) => setQuery(e.target.value)} />
            {onOpenPalette && !query && (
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
        {shown.map((s) => {
          // Search results are ordered by relevance, and the archive by date: no pinned group there.
          const g: Key = s.pinned && !needle && !inArchive ? "sidebar.pinned" : group(s.updated_at);
          const header = g !== lastGroup ? ((lastGroup = g), <div className="conv-group">{t(g)}</div>) : null;
          return (
            <div key={s.id}>
              {header}
              <div className={`conv ${s.id === selected ? "active" : ""} ${unread.has(s.id) ? "unread" : ""}`} onClick={() => navigate("chat", s.id)} title={s.title || t("common.untitled")}>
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
        })}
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
        <button className="sb-settings" onClick={onOpenSettings} title={t("settings.openHint", { shortcut: SETTINGS_SHORTCUT })} aria-label={t("settings.title")}>
          <SettingsIcon size={16} />
          <span className="sb-settings-label">{t("settings.title")}</span>
          <kbd className="sb-shortcut">{SETTINGS_SHORTCUT}</kbd>
        </button>
      </div>
      </motion.div>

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
            <a role="menuitem" className="menu-item" href={sessions.exportUrl(menuItem.id)} download={`oort-${menuItem.id}.json`} onClick={() => setMenu(null)}>
              {t("sidebar.exportJson")}
            </a>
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
          <Modal key="confirm-archived" title={t("sidebar.deleteArchivedTitle")} onClose={() => setConfirmArchived(false)}>
            <p>{t("sidebar.deleteArchivedBody", { count: archivedItems.length })}</p>
            <div className="row">
              <span className="spacer" />
              <button className="btn" onClick={() => setConfirmArchived(false)}>
                {t("common.keep")}
              </button>
              <button className="btn danger" onClick={() => void removeArchived()}>
                {t("common.deleteConfirm")}
              </button>
            </div>
          </Modal>
        )}
        {confirm && (
          <Modal key="confirm" title={t("sidebar.deleteTitle")} onClose={() => setConfirm(null)}>
            <p>
              {t("sidebar.deleteBody", { title: confirm.title || t("common.untitled") })}
            </p>
            <div className="row">
              <span className="spacer" />
              <button className="btn" onClick={() => setConfirm(null)}>
                {t("common.keep")}
              </button>
              <button className="btn danger" onClick={() => remove(confirm)}>
                {t("common.deleteConfirm")}
              </button>
            </div>
          </Modal>
        )}
      </AnimatePresence>
    </motion.aside>
  );
}
