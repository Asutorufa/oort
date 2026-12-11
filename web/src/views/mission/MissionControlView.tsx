import { AnimatePresence } from "motion/react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { errorText } from "../../api";
import { CARD_STATUSES, missionControl, type CardStatus } from "../../api/missionControl";
import { projects } from "../../api/projects";
import { MenuIcon, PlusIcon, SearchIcon } from "../../brand/Icons";
import { AcpQuotaPill } from "../../components/chat/AcpQuotaPill";
import { SegmentedControl } from "../../components/ui/controls";
import { navigate } from "../../hooks/useHashRoute";
import { useMissionBoard } from "../../hooks/useMissionBoard";
import { useResource } from "../../hooks/useResource";
import { useViewport } from "../../hooks/useViewport";
import { useT } from "../../i18n";
import { batchItems, boardProjects, filterCards, formatCost, groupByStatus, type ProtocolFilter } from "../../lib/missionBoard";
import { useUnread } from "../../lib/unread";
import { DispatchModal } from "./DispatchModal";
import { MissionCard, STATUS_DOT, type CardActions, type DrawerTab } from "./MissionCard";
import { MissionList } from "./MissionList";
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

/**
 * Mission Control (#199): every top-level Native, ACP and Codex app-server session on one live
 * board, fed by a single multiplexed SSE stream. Approve, steer, review and dispatch from here.
 */
export function MissionControlView({ visible, onOpenMenu }: { visible: boolean; onOpenMenu?: () => void }) {
  const t = useT();
  const { isPhone, isTablet } = useViewport();
  const { board, connection, loaded } = useMissionBoard(visible);
  const projectList = useResource(projects.list);
  const unread = useUnread();

  const [layout, setLayout] = useState<Layout>(loadLayout);
  const [project, setProject] = useState<string | null>(null);
  const [protocol, setProtocol] = useState<ProtocolFilter>("all");
  const [query, setQuery] = useState("");
  const [phoneTab, setPhoneTab] = useState<CardStatus>("needs_approval");
  const [inspect, setInspect] = useState<{ id: string; tab: DrawerTab } | null>(null);
  const [dispatching, setDispatching] = useState(false);
  const [toast, setToast] = useState<{ text: string; danger?: boolean } | null>(null);
  const [batchBusy, setBatchBusy] = useState(false);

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
  const spend = formatCost(counts?.spend_usd) ?? "$0.00";
  // Two columns on tablets, one status at a time on phones (the list stays a list).
  const phoneBoard = isPhone && layout === "board";

  return (
    <section className={`mission ${isTablet ? "is-tablet" : ""} ${isPhone ? "is-phone" : ""}`} aria-label={t("mc.title")} hidden={!visible}>
      <header className="mc-head">
        <div className="mc-head-left">
          {onOpenMenu && (
            <button type="button" className="insp-icon mobile-menu-btn" onClick={onOpenMenu} aria-label={t("sidebar.openMenu")} title={t("sidebar.openMenu")}>
              <MenuIcon size={17} />
            </button>
          )}
          <h2>{t("mc.title")}</h2>
          <span className={`mc-live mono ${connection === "live" ? "on" : ""}`} role="status">
            <span className={`mc-dot ${connection === "live" ? "ok pulse" : "warn"}`} />
            {connection === "live" ? t("mc.live") : t("mc.reconnecting")}
          </span>
        </div>
        <div className="mc-head-right">
          <label className="mc-search">
            <SearchIcon size={14} />
            <input value={query} placeholder={t("mc.searchPlaceholder")} aria-label={t("mc.searchPlaceholder")} onChange={(e) => setQuery(e.target.value)} />
          </label>
          {!isPhone && board.quotas.map((q) => <AcpQuotaPill key={q.agent_id} limits={q.limits} />)}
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
          <button type="button" className="small" disabled={batch.length === 0 || batchBusy} title={t("mc.batchApproveHint")} onClick={runBatch}>
            {t("mc.batchApprove", { count: batch.length })}
          </button>
          <button type="button" className="small primary" onClick={() => setDispatching(true)}>
            <PlusIcon size={14} />
            {t("mc.dispatch")}
          </button>
        </div>
      </header>

      <div className="mc-subhead">
        <div className="mc-filters">
          <div className="mc-project-pills" role="group" aria-label={t("mc.dispatch.project")}>
            <button type="button" className={`mc-chip ${project == null ? "on" : ""}`} onClick={() => setProject(null)}>
              {t("mc.allProjects")}
            </button>
            {projectPills.map((p) => (
              <button key={p.id} type="button" className={`mc-chip ${project === p.id ? "on" : ""}`} onClick={() => setProject(p.id)}>
                {p.name}
              </button>
            ))}
          </div>
          <SegmentedControl<ProtocolFilter>
            value={protocol}
            onChange={setProtocol}
            size="sm"
            ariaLabel={t("mc.dispatch.backend")}
            options={(["all", "native", "codex_app_server", "acp"] as const).map((p) => ({ value: p, label: t(`mc.protocol.${p}`) }))}
          />
        </div>
        {counts && (
          <dl className="mc-kpis mono">
            <div>
              <dt>{t("mc.kpi.running")}</dt>
              <dd>{counts.running}</dd>
            </div>
            <div>
              <dt>{t("mc.kpi.worktreeFiles")}</dt>
              <dd>{counts.worktree_files}</dd>
            </div>
            <div>
              <dt>{t("mc.kpi.spend")}</dt>
              <dd>{spend}</dd>
            </div>
          </dl>
        )}
      </div>

      {phoneBoard && (
        <div className="mc-phone-tabs" role="tablist">
          {CARD_STATUSES.map((s) => (
            <button key={s} type="button" role="tab" aria-selected={phoneTab === s} className={phoneTab === s ? "on" : ""} onClick={() => setPhoneTab(s)}>
              <span className={`mc-dot ${STATUS_DOT[s]}`} />
              {t(`mc.col.${s}`)}
              <span className="mc-count mono">{columns[s].length}</span>
            </button>
          ))}
        </div>
      )}

      <div className="mc-scroll">
        {!loaded ? (
          <p className="mc-muted mc-empty">{t("mc.drawer.loading")}</p>
        ) : cards.length === 0 ? (
          <p className="mc-muted mc-empty">{t("mc.empty")}</p>
        ) : layout === "list" ? (
          <MissionList cards={cards} unread={unread} actions={actions} />
        ) : (
          <div className="mc-board">
            {(phoneBoard ? [phoneTab] : CARD_STATUSES).map((s) => (
              <section key={s} className={`mc-col is-${s}`} aria-label={t(`mc.col.${s}`)}>
                {!phoneBoard && (
                  <h3 className="mc-col-head">
                    <span className={`mc-dot ${STATUS_DOT[s]}`} />
                    {t(`mc.col.${s}`)}
                    <span className="mc-count mono">{columns[s].length}</span>
                  </h3>
                )}
                <div className="mc-col-cards">
                  {columns[s].length === 0 && <p className="mc-muted mc-col-empty">{t("mc.col.empty")}</p>}
                  {columns[s].map((c) => (
                    <MissionCard key={c.session_id} c={c} unread={unread.has(c.session_id)} actions={actions} />
                  ))}
                </div>
              </section>
            ))}
          </div>
        )}
      </div>

      {toast && (
        <div className={`mc-toast ${toast.danger ? "danger" : ""}`} role="status" onClick={() => setToast(null)}>
          {toast.text}
        </div>
      )}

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
