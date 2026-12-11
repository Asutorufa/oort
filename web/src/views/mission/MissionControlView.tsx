import { AnimatePresence, LayoutGroup, motion, useReducedMotion } from "motion/react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { errorText } from "../../api";
import { CARD_STATUSES, missionControl, type CardStatus } from "../../api/missionControl";
import { projects } from "../../api/projects";
import { DoneAllIcon, MenuIcon, PlusIcon, SearchIcon } from "../../brand/Icons";
import { AcpQuotaPill } from "../../components/chat/AcpQuotaPill";
import { SegmentedControl } from "../../components/ui/controls";
import { navigate } from "../../hooks/useHashRoute";
import { useMissionBoard } from "../../hooks/useMissionBoard";
import { useResource } from "../../hooks/useResource";
import { useViewport } from "../../hooks/useViewport";
import { useT } from "../../i18n";
import { COMMAND_PALETTE_SHORTCUT } from "../../lib/shortcuts";
import { batchItems, boardKpis, MISSION_FOCUS_SEARCH, boardProjects, filterCards, formatCost, groupByStatus, type ProtocolFilter } from "../../lib/missionBoard";
import { enter, fade, spring } from "../../lib/motion";
import { useUnread } from "../../lib/unread";
import { DispatchModal } from "./DispatchModal";
import { MissionCard, STATUS_DOT, type CardActions, type DrawerTab } from "./MissionCard";
import { MissionList } from "./MissionList";
import { Count } from "./motion";
import { QuickInspector } from "./QuickInspector";

type Layout = "board" | "list";
const LAYOUT_KEY = "oort.mission.layout";

function loadLayout(): Layout {
  try {
    return localStorage.getItem(LAYOUT_KEY) === "list" ? "list" : "board";
  } catch {
    return "board";
  }
}

/** Idle cards loaded per page ("Show more" loads another). */
const IDLE_PAGE = 20;
/** Columns longer than this skip the layout animation (measuring each card on every change). */
const LAYOUT_ANIMATION_MAX = 20;

/**
 * Mission Control (#199): every top-level Native, ACP and Codex app-server session on one live
 * board, fed by a single multiplexed SSE stream. Approve, steer, review and dispatch from here.
 */
export function MissionControlView({ visible, onOpenMenu }: { visible: boolean; onOpenMenu?: () => void }) {
  const t = useT();
  const { isPhone, isTablet } = useViewport();
  const [idleLimit, setIdleLimit] = useState(IDLE_PAGE);
  const { board, connection, loaded } = useMissionBoard(visible, idleLimit);
  const projectList = useResource(projects.list);
  const unread = useUnread();
  const reduced = useReducedMotion();
  const slide = reduced ? { duration: 0 } : spring;

  const [layout, setLayout] = useState<Layout>(loadLayout);
  const [project, setProject] = useState<string | null>(null);
  const [protocol, setProtocol] = useState<ProtocolFilter>("all");
  const [query, setQuery] = useState("");
  const [phoneTab, setPhoneTab] = useState<CardStatus>("needs_approval");
  const [inspect, setInspect] = useState<{ id: string; tab: DrawerTab } | null>(null);
  const [dispatching, setDispatching] = useState(false);
  const [toast, setToast] = useState<{ text: string; danger?: boolean } | null>(null);
  const [batchBusy, setBatchBusy] = useState(false);
  const searchRef = useRef<HTMLInputElement>(null);

  // The palette shortcut focuses the board filter while the board is open (App routes it here).
  useEffect(() => {
    const focus = () => {
      searchRef.current?.focus();
      searchRef.current?.select();
    };
    window.addEventListener(MISSION_FOCUS_SEARCH, focus);
    return () => window.removeEventListener(MISSION_FOCUS_SEARCH, focus);
  }, []);

  useEffect(() => {
    try {
      localStorage.setItem(LAYOUT_KEY, layout);
    } catch {
      // Storage is blocked; the choice lasts for this visit.
    }
  }, [layout]);

  useEffect(() => {
    if (!toast) return;
    const h = window.setTimeout(() => setToast(null), 5000);
    return () => window.clearTimeout(h);
  }, [toast]);

  const all = useMemo(() => Object.values(board.cards), [board.cards]);
  const cards = useMemo(() => filterCards(all, { project, protocol, query }), [all, project, protocol, query]);
  const columns = useMemo(() => groupByStatus(cards), [cards]);
  const batch = useMemo(() => batchItems(cards), [cards]);
  const projectPills = useMemo(() => boardProjects(all, projectList.data ?? []), [all, projectList.data]);
  const inspected = inspect ? board.cards[inspect.id] : undefined;

  const onError = useCallback((text: string) => setToast({ text, danger: true }), []);
  const openChat = useCallback((id: string) => navigate("chat", id), []);
  const actions: CardActions = useMemo(
    () => ({ inspect: (id, tab = "activity") => setInspect({ id, tab }), openChat, onError }),
    [openChat, onError],
  );
  const closeDrawer = useCallback(() => setInspect(null), []);

  const runBatch = async () => {
    if (batch.length === 0) return;
    setBatchBusy(true);
    try {
      const r = await missionControl.batchApprove(batch);
      setToast({ text: t("mc.batchDone", { approved: r.approved, rejected: r.rejected }) });
    } catch (e) {
      onError(errorText(e));
    } finally {
      setBatchBusy(false);
    }
  };

  const counts = board.counts;
  // While a filter narrows the board, the KPIs describe what is on screen.
  const filtering = project != null || protocol !== "all" || query.trim() !== "";
  const kpis = filtering ? boardKpis(cards) : counts;
  const spend = formatCost(kpis?.spend_usd) ?? "$0.00";
  const moreIdle = !!counts?.has_more_idle;
  const showMore = moreIdle && (
    <button type="button" className="mc-btn tertiary sm mc-more" onClick={() => setIdleLimit((n) => n + IDLE_PAGE)}>
      {t("mc.showMoreIdle")}
    </button>
  );
  const colCount = (s: CardStatus) => (s === "idle" && !filtering && counts ? Math.max(counts.idle, columns.idle.length) : columns[s].length);
  // Two columns on tablets, one status at a time on phones (the list stays a list).
  const phoneBoard = isPhone && layout === "board";

  return (
    <section className={`mission ${isTablet ? "is-tablet" : ""} ${isPhone ? "is-phone" : ""}`} aria-label={t("mc.title")} hidden={!visible}>
      <header className="mc-head">
        <div className="mc-row">
          <div className="mc-row-left">
            {onOpenMenu && (
              <button type="button" className="insp-icon mobile-menu-btn" onClick={onOpenMenu} aria-label={t("sidebar.openMenu")} title={t("sidebar.openMenu")}>
                <MenuIcon size={17} />
              </button>
            )}
            <h2 className="mc-title">{t("mc.title")}</h2>
            <span className={`mc-live mono ${connection === "live" ? "on" : "off"}`} role="status">
              <span className={`mc-dot ${connection === "live" ? "ok" : "warn"}`} />
              {connection === "live" ? t("mc.live") : t("mc.reconnecting")}
            </span>
            <label className="mc-search">
              <SearchIcon size={15} />
              <input
                ref={searchRef}
                value={query}
                placeholder={t("mc.searchPlaceholder")}
                aria-label={t("mc.searchPlaceholder")}
                onChange={(e) => setQuery(e.target.value)}
              />
              {!isPhone && <kbd className="mc-kbd mono">{COMMAND_PALETTE_SHORTCUT}</kbd>}
            </label>
          </div>
          <div className="mc-row-right">
            {!isPhone &&
              board.quotas.map((q) => (
                <span key={q.agent_id} className="mc-quota" title={q.agent_name}>
                  <AcpQuotaPill limits={q.limits} />
                </span>
              ))}
            <SegmentedControl<Layout>
              value={layout}
              onChange={setLayout}
              size="sm"
              ariaLabel={t("mc.view.board")}
              options={[
                { value: "board", label: t("mc.view.board") },
                { value: "list", label: t("mc.view.list") },
              ]}
            />
            <button type="button" className="mc-btn outline" disabled={batch.length === 0 || batchBusy} title={t("mc.batchApproveHint")} onClick={runBatch}>
              <span className="mc-ok-icon">
                <DoneAllIcon size={15} />
              </span>
              {t("mc.batchApprove", { count: batch.length })}
            </button>
            <button type="button" className="mc-btn primary" onClick={() => setDispatching(true)}>
              <PlusIcon size={15} />
              {t("mc.dispatch")}
            </button>
          </div>
        </div>

        <div className="mc-row">
          <div className="mc-row-left mc-filters">
            <div className="mc-project-pills" role="group" aria-label={t("mc.dispatch.project")}>
              {[{ id: null as string | null, name: t("mc.allProjects") }, ...projectPills].map((p) => (
                <button key={p.id ?? "all"} type="button" className={`mc-chip ${project === p.id ? "on" : ""}`} aria-pressed={project === p.id} onClick={() => setProject(p.id)}>
                  {project === p.id && <motion.span layoutId="mc-chip-on" className="mc-chip-pill" transition={slide} />}
                  <span className="mc-chip-label">{p.name}</span>
                </button>
              ))}
            </div>
            <span className="mc-divider" aria-hidden="true" />
            <div className="mc-tabs" role="radiogroup" aria-label={t("mc.dispatch.backend")}>
              {(["all", "native", "codex_app_server", "acp"] as const).map((p) => (
                <button key={p} type="button" role="radio" aria-checked={protocol === p} className={`mc-tab ${protocol === p ? "on" : ""}`} onClick={() => setProtocol(p)}>
                  {protocol === p && <motion.span layoutId="mc-tab-on" className="mc-tab-pill" transition={slide} />}
                  <span className="mc-chip-label">{t(`mc.protocol.${p}`)}</span>
                </button>
              ))}
            </div>
          </div>
          {kpis && (
            <div className="mc-kpis mono">
              <span>
                <Count n={kpis.running} className="mc-kpi-value" /> {t("mc.kpi.running")}
              </span>
              <span aria-hidden="true">·</span>
              <span>
                <Count n={kpis.worktree_files} className="mc-kpi-value" /> {t("mc.kpi.worktreeFiles")}
              </span>
              <span aria-hidden="true">·</span>
              <span>
                <Count n={spend} className="mc-kpi-value" /> {t("mc.kpi.spend")}
              </span>
            </div>
          )}
        </div>
      </header>

      {phoneBoard && (
        <div className="mc-phone-tabs" role="tablist">
          {CARD_STATUSES.map((s) => (
            <button key={s} type="button" role="tab" aria-selected={phoneTab === s} className={phoneTab === s ? "on" : ""} onClick={() => setPhoneTab(s)}>
              {phoneTab === s && <motion.span layoutId="mc-phone-tab-on" className="mc-chip-pill" transition={slide} />}
              <span className="mc-chip-label">
                <span className={`mc-dot ${STATUS_DOT[s]}`} />
                {t(`mc.col.${s}`)}
                <Count n={colCount(s)} />
              </span>
            </button>
          ))}
        </div>
      )}

      <div className="mc-scroll">
        <AnimatePresence mode="wait" initial={false}>
          {!loaded ? (
            <motion.p key="loading" className="mc-muted mc-empty" exit={{ opacity: 0 }} transition={fade}>
              {t("mc.drawer.loading")}
            </motion.p>
          ) : cards.length === 0 ? (
            <motion.p key="empty" className="mc-muted mc-empty" variants={enter} initial="hidden" animate="shown" exit={{ opacity: 0 }}>
              {t("mc.empty")}
            </motion.p>
          ) : layout === "list" ? (
            <motion.div key="list" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={fade}>
              <MissionList cards={cards} unread={unread} actions={actions} />
              {showMore}
            </motion.div>
          ) : (
            <motion.div key="board" className="mc-board" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={fade}>
              <LayoutGroup id="mc-board">
                {(phoneBoard ? [phoneTab] : CARD_STATUSES).map((s) => (
                  <section key={s} className={`mc-col is-${s}`} aria-label={t(`mc.col.${s}`)}>
                    {!phoneBoard && (
                      <div className="mc-col-head">
                        <h3>
                          <span className={`mc-dot lg ${STATUS_DOT[s]}`} />
                          {t(`mc.col.${s}`)}
                        </h3>
                        <Count n={colCount(s)} className="mc-pill neutral mono" />
                      </div>
                    )}
                    <div className="mc-col-cards">
                      <AnimatePresence mode="popLayout" initial={false}>
                        {columns[s].map((c) => (
                          <MissionCard
                            key={c.session_id}
                            c={c}
                            unread={unread.has(c.session_id)}
                            actions={actions}
                            animateLayout={columns[s].length <= LAYOUT_ANIMATION_MAX}
                          />
                        ))}
                    </AnimatePresence>
                    {s === "idle" && showMore}
                  </div>
                </section>
              ))}
            </LayoutGroup>
          </motion.div>
        )}
        </AnimatePresence>
      </div>

      <AnimatePresence>
        {toast && (
          <motion.div
            key={toast.text}
            className={`mc-toast ${toast.danger ? "danger" : ""}`}
            role="status"
            onClick={() => setToast(null)}
            initial={{ opacity: 0, y: 12, x: "-50%" }}
            animate={{ opacity: 1, y: 0, x: "-50%", transition: slide }}
            exit={{ opacity: 0, y: 8, x: "-50%", transition: { duration: 0.14 } }}
          >
            {toast.text}
          </motion.div>
        )}
      </AnimatePresence>

      <AnimatePresence>
        {inspect && inspected && (
          <QuickInspector
            key="mc-drawer"
            card={inspected}
            tab={inspect.tab}
            onTab={(tab) => setInspect({ id: inspect.id, tab })}
            onClose={closeDrawer}
            openChat={openChat}
            onError={onError}
          />
        )}
      </AnimatePresence>
      <AnimatePresence>
        {dispatching && (
          <DispatchModal
            key="mc-dispatch"
            initialProject={project}
            onClose={() => setDispatching(false)}
            onDispatched={(id, warning) => {
              setDispatching(false);
              if (warning) setToast({ text: warning, danger: true });
              setInspect({ id, tab: "activity" });
            }}
          />
        )}
      </AnimatePresence>
    </section>
  );
}
