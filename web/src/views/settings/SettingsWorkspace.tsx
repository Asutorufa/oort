import { AnimatePresence, LayoutGroup, motion, useIsPresent, useReducedMotion } from "motion/react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { analytics, BUDGET_CHANGED, type BudgetState } from "../../api/analytics";
import { HeaderSlot } from "../../components/settings/MasterDetail";
import { ArrowLeftIcon, BoltIcon, BotIcon, BranchIcon, ChartIcon, CheckIcon, ChevronDown, ClockIcon, FolderIcon, LayersIcon, BellIcon, LockIcon, MemoryIcon, ModelIcon, MonitorIcon, PaletteIcon, PuzzleIcon, ServerIcon, ShieldIcon, SparkIcon, StickerIcon, ToolIcon } from "../../brand/Icons";
import { Popover } from "../../components/ui";
import { href, navigate, type SettingsView } from "../../hooks/useHashRoute";
import { usePaneSlide } from "../../hooks/usePaneSlide";
import { useViewport } from "../../hooks/useViewport";
import { useT, type Key } from "../../i18n";
import { PagerPane, useSlide } from "../../layout/Pager";
import { fade, foldingCard, glide } from "../../lib/motion";
import { selectedIn, sideOfNext } from "../../lib/paneSlide";
import { useSimplified } from "../../lib/uiMode";
import { AcpAgentsView } from "../AcpAgentsView";
import { ApprovalRulesView } from "../ApprovalRulesView";
import { PluginsView } from "../automation/PluginsView";
import { SchedulesView } from "../automation/SchedulesView";
import { TriggersView } from "../automation/TriggersView";
import { DesktopTrayView } from "../DesktopTrayView";
import { McpView } from "../McpView";
import { MemoriesView } from "../MemoriesView";
import { PresetsView } from "../PresetsView";
import { ProjectsView } from "../ProjectsView";
import { ProvidersView } from "../ProvidersView";
import { SandboxView } from "../SandboxView";
import { SkillsView } from "../SkillsView";
import { SshHostsView } from "../SshHostsView";
import { StickersView } from "../StickersView";
import { WorktreesView } from "../WorktreesView";
import { UsageView } from "../usage/UsageView";
import { NotificationsView } from "../notifications/NotificationsView";
import { GeneralSettings } from "./GeneralSettings";

interface Page {
  view: SettingsView;
  label: Key;
  description: Key;
  icon: ReactNode;
}

const GROUPS: { title: Key; pages: Page[] }[] = [
  {
    title: "settings.groupApp",
    pages: [
      { view: "general", label: "settings.general", description: "settings.general.desc", icon: <PaletteIcon size={16} /> },
      { view: "desktop", label: "nav.desktop", description: "settings.desktop.desc", icon: <MonitorIcon size={16} /> },
      { view: "usage", label: "usage.title", description: "usage.desc", icon: <ChartIcon size={16} /> },
      { view: "notifications", label: "settings.notifications.title", description: "settings.notifications.desc", icon: <BellIcon size={16} /> },
    ],
  },
  {
    title: "settings.groupAgent",
    pages: [
      { view: "projects", label: "nav.projects", description: "settings.projects.desc", icon: <FolderIcon size={16} /> },
      { view: "ssh", label: "nav.ssh", description: "settings.ssh.desc", icon: <ServerIcon size={16} /> },
      { view: "worktrees", label: "nav.worktrees", description: "settings.worktrees.desc", icon: <BranchIcon size={16} /> },
      { view: "models", label: "nav.models", description: "settings.models.desc", icon: <ModelIcon size={16} /> },
      { view: "acp", label: "nav.acp", description: "settings.acp.desc", icon: <BotIcon size={16} /> },
      { view: "presets", label: "nav.presets", description: "settings.presets.desc", icon: <LayersIcon size={16} /> },
      { view: "schedules", label: "nav.schedules", description: "settings.schedules.desc", icon: <ClockIcon size={16} /> },
      { view: "triggers", label: "nav.triggers", description: "settings.triggers.desc", icon: <BoltIcon size={16} /> },
      { view: "mcp", label: "nav.tools", description: "settings.mcp.desc", icon: <ToolIcon size={16} /> },
      { view: "plugins", label: "nav.plugins", description: "settings.plugins.desc", icon: <PuzzleIcon size={16} /> },
      { view: "approvals", label: "nav.approvals", description: "settings.approvals.desc", icon: <ShieldIcon size={16} /> },
      { view: "sandbox", label: "nav.sandbox", description: "settings.sandbox.desc", icon: <LockIcon size={16} /> },
      { view: "skills", label: "nav.skills", description: "settings.skills.desc", icon: <SparkIcon size={16} /> },
      { view: "stickers", label: "nav.stickers", description: "settings.stickers.desc", icon: <StickerIcon size={16} /> },
      { view: "memories", label: "nav.memories", description: "settings.memories.desc", icon: <MemoryIcon size={16} /> },
    ],
  },
];

/** Top to bottom in the rail; the pages themselves slide in the same order. */
const ORDER = GROUPS.flatMap((g) => g.pages);

/** Where this month stands against the budget (`null` until known); only shown as a quiet dot. */
function useBudgetState(): BudgetState | null {
  const [state, setState] = useState<BudgetState | null>(null);
  useEffect(() => {
    // A failed check just leaves the dot as it was.
    const check = () => void analytics.budget().then((b) => setState(b.status), () => {});
    check();
    window.addEventListener(BUDGET_CHANGED, check);
    const timer = window.setInterval(check, 60_000);
    return () => {
      window.removeEventListener(BUDGET_CHANGED, check);
      window.clearInterval(timer);
    };
  }, []);
  return state;
}

/** On a phone these pages put their title and main button into the top bar (#43, #53, #205). */
/** What Everyday's settings show (#255); the rest is one click away ("Show all settings"). */
const EVERYDAY_PAGES: SettingsView[] = ["general", "desktop", "usage", "notifications", "models", "stickers", "memories", "schedules"];

const BAR_PAGES: SettingsView[] = ["schedules", "triggers", "plugins", "notifications"];

/** The details of the page's list; the list stands beside them. */
const detailsIn = (page: HTMLElement | null) => page?.querySelector<HTMLElement>("[data-pane]") ?? null;

function SettingsPage({ view, id: picked, page, barSlot }: { view: SettingsView; id: string | null; page: Page; barSlot: HTMLElement | null | undefined }) {
  const t = useT();
  const [ownSlot, setSlot] = useState<HTMLDivElement | null>(null);
  // `undefined`: the page has its usual header.
  const inBar = barSlot !== undefined;
  // The bar belongs to one page at a time: on its way out a page takes its buttons with it.
  const present = useIsPresent();
  const slot = !inBar ? ownSlot : present ? barSlot : null;
  const root = useRef<HTMLDivElement>(null);
  // The first item opens with the page, and a new one that was just saved stays where it is.
  const id = usePaneSlide(picked, String, (from, to) => {
    const pane = () => detailsIn(root.current);
    const entry = () => selectedIn([pane()?.parentElement], pane());
    if (!to || (!from && !entry()) || (from === "new" && pane()?.contains(document.activeElement))) return null;
    // The button for a new one stands above the list.
    if (from === "new" || to === "new") return { pane, side: () => (to === "new" ? "above" : "below") };
    return { pane, side: sideOfNext(entry) };
  });
  const widthClass = view === "general" ? "" : view === "usage" ? "usage-page" : view === "mcp" ? "widest" : "wide";

  return (
    <div ref={root} className={`settings-container ${widthClass} ${BAR_PAGES.includes(view) ? "au-page" : ""}`}>
      {!inBar && (
        <header className="settings-head">
          <div>
            <h1>{t(page.label)}</h1>
            <p>{t(page.description)}</p>
          </div>
          <div className="settings-actions" ref={setSlot} />
        </header>
      )}
      <div className="settings-body">
        {/* Its own layoutId namespace: a list highlight never flies in from another page. */}
        <LayoutGroup id={view}>
          <HeaderSlot.Provider value={slot}>
            {view === "general" && <GeneralSettings />}
            {view === "desktop" && <DesktopTrayView />}
            {view === "usage" && <UsageView />}
            {view === "notifications" && <NotificationsView selected={id} />}
            {view === "projects" && <ProjectsView selected={id} />}
            {view === "ssh" && <SshHostsView selected={id} />}
            {view === "stickers" && <StickersView selected={id} />}
            {view === "worktrees" && <WorktreesView />}
            {view === "models" && <ProvidersView selected={id} />}
            {view === "acp" && <AcpAgentsView selected={id} />}
            {view === "presets" && <PresetsView selected={id} />}
            {view === "schedules" && <SchedulesView selected={id} />}
            {view === "triggers" && <TriggersView selected={id} />}
            {view === "plugins" && <PluginsView selected={id} />}
            {view === "mcp" && <McpView selected={id} />}
            {view === "approvals" && <ApprovalRulesView />}
            {view === "sandbox" && <SandboxView />}
            {view === "skills" && <SkillsView selected={id} />}
            {view === "memories" && <MemoriesView selected={id} />}
          </HeaderSlot.Provider>
        </LayoutGroup>
      </div>
    </div>
  );
}

/** Full-viewport settings: a navigation rail and one page. Covers the (still mounted) chat. */
export function SettingsWorkspace({ view, id, onClose }: { view: SettingsView; id: string | null; onClose: () => void }) {
  const t = useT();
  const { isPhone } = useViewport();
  const present = useIsPresent();
  const root = useRef<HTMLDivElement>(null);
  // Again when it is reopened while still sliding out.
  useEffect(() => {
    if (present) root.current?.focus({ preventScroll: true });
  }, [present]);
  const [navMenuOpen, setNavMenuOpen] = useState(false);
  const navMenuBtnRef = useRef<HTMLButtonElement>(null);
  const budget = useBudgetState();
  const pageAt = ORDER.findIndex((p) => p.view === view);
  const page = ORDER[pageAt];
  const slide = useSlide(pageAt);
  const ownBar = isPhone && BAR_PAGES.includes(view);
  const [barSlot, setBarSlot] = useState<HTMLDivElement | null>(null);
  const hasBudgetAlert = budget === "warning" || budget === "exceeded";
  // Everyday lists only everyday pages, unless asked for all or a developer page is open (a link).
  const simplified = useSimplified();
  const reduced = !!useReducedMotion();
  const [showAll, setShowAll] = useState(false);
  const trimmed = simplified && !showAll && EVERYDAY_PAGES.includes(view);
  const groups = trimmed ? GROUPS.map((g) => ({ ...g, pages: g.pages.filter((p) => EVERYDAY_PAGES.includes(p.view)) })).filter((g) => g.pages.length > 0) : GROUPS;
  const moreToggle = simplified && (
    <button type="button" className="settings-more" title={trimmed ? t("everyday.settings.hint") : undefined} onClick={() => setShowAll(trimmed)}>
      {t(trimmed ? "everyday.settings.showAll" : "everyday.settings.showFewer")}
    </button>
  );

  return (
    <motion.div
      ref={root}
      className="settings"
      role="dialog"
      aria-modal="true"
      aria-label={t("settings.title")}
      tabIndex={-1}
      // Follows the shell, which leaves to the top at the same pace (App).
      initial={{ y: "100%" }}
      animate={{ y: "0%" }}
      exit={{ y: "100%" }}
      transition={glide}
      // The chat can be used at once, not only when this has left.
      inert={!present}
    >
      {isPhone ? (
        <header className={`settings-mobile-bar ${ownBar ? "is-page" : ""}`}>
          <button type="button" className="settings-back" onClick={onClose} aria-label={t("settings.back")}>
            <ArrowLeftIcon size={ownBar ? 18 : 15} />
            {!ownBar && <span>{t("settings.back")}</span>}
          </button>
          <button
            ref={navMenuBtnRef}
            type="button"
            className={`settings-mobile-picker ${navMenuOpen ? "open" : ""}`}
            aria-expanded={navMenuOpen}
            aria-haspopup="menu"
            onClick={() => setNavMenuOpen((o) => !o)}
          >
            {!ownBar && <span className="settings-mobile-picker-icon">{page.icon}</span>}
            <motion.span key={view} className="settings-mobile-picker-label" initial={{ opacity: 0 }} animate={{ opacity: 1 }} transition={fade}>
              {t(page.label)}
            </motion.span>
            {hasBudgetAlert && view !== "usage" && (
              <i className={`u-alert is-${budget}`} role="img" aria-label={t(`usage.alert.${budget}`)} />
            )}
            <ChevronDown size={14} />
          </button>
          <Popover
            anchor={navMenuBtnRef}
            open={navMenuOpen}
            onClose={() => setNavMenuOpen(false)}
            placement="bottom"
            align={ownBar ? "start" : "end"}
            className="menu-pop settings-mobile-menu"
            role="menu"
          >
            <div className="menu-list">
              {groups.map((g) => (
                <div key={g.title} className="settings-mobile-group">
                  <div className="settings-mobile-group-title">{t(g.title)}</div>
                  {g.pages.map((p) => {
                    const active = p.view === view;
                    return (
                      <button
                        key={p.view}
                        type="button"
                        role="menuitemradio"
                        aria-checked={active}
                        className={`menu-item ${active ? "active" : ""}`}
                        onClick={() => {
                          setNavMenuOpen(false);
                          navigate(p.view);
                        }}
                      >
                        <span className="menu-item-icon">{p.icon}</span>
                        <span className="menu-item-label">{t(p.label)}</span>
                        {p.view === "usage" && hasBudgetAlert && (
                          <i className={`u-alert is-${budget}`} role="img" aria-label={t(`usage.alert.${budget}`)} />
                        )}
                        {active && (
                          <span className="menu-item-check">
                            <CheckIcon size={14} />
                          </span>
                        )}
                      </button>
                    );
                  })}
                </div>
              ))}
              {moreToggle}
            </div>
          </Popover>
          {ownBar && <div className="settings-actions" ref={setBarSlot} />}
        </header>
      ) : (
        <aside className="settings-rail">
          <button className="settings-back" onClick={onClose}>
            <ArrowLeftIcon size={15} />
            {t("settings.back")}
          </button>
          <AnimatePresence initial={false}>
            {groups.map((g) => (
              <motion.nav key={g.title} aria-label={t(g.title)} variants={foldingCard(0, reduced)} initial="closed" animate="open" exit="closed">
                <div className="settings-group">{t(g.title)}</div>
                <AnimatePresence initial={false}>
                  {g.pages.map((p) => (
                    <motion.div key={p.view} variants={foldingCard(1, reduced)} initial="closed" animate="open" exit="closed">
                      <a href={href(p.view)} className={`settings-nav ${p.view === view ? "active" : ""}`} aria-current={p.view === view ? "page" : undefined}>
                        {p.view === view && <motion.span layoutId="settings-nav-active" className="nav-highlight" transition={glide} />}
                        {p.icon}
                        <span>{t(p.label)}</span>
                        {p.view === "usage" && hasBudgetAlert && (
                          <i className={`u-alert is-${budget}`} role="img" aria-label={t(`usage.alert.${budget}`)} title={t(`usage.alert.${budget}`)} />
                        )}
                      </a>
                    </motion.div>
                  ))}
                </AnimatePresence>
              </motion.nav>
            ))}
          </AnimatePresence>
          {moreToggle}
        </aside>
      )}
      <div className="settings-content">
        {/* Both pages move at once (no mode="wait"), so there is never a blank frame. */}
        <AnimatePresence initial={false} custom={slide}>
          <PagerPane key={view} at={pageAt} slide={slide} className="settings-pane">
            <SettingsPage view={view} id={id} page={page} barSlot={ownBar ? barSlot : undefined} />
          </PagerPane>
        </AnimatePresence>
      </div>
    </motion.div>
  );
}
