import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { errorText, sessions } from "../../api";
import { missionControl, type MissionSessionCard } from "../../api/missionControl";
import { projects } from "../../api/projects";
import { DoneAllIcon } from "../../brand/Icons";
import { ConfirmModal } from "../../components/common";
import { navigate } from "../../hooks/useHashRoute";
import { useMissionBoard } from "../../hooks/useMissionBoard";
import { useMinute } from "../../hooks/useNow";
import { useResource } from "../../hooks/useResource";
import { useViewport } from "../../hooks/useViewport";
import { useT } from "../../i18n";
import { deleteDraft } from "../../lib/drafts";
import { boardKpis, boardProjects, filterCards, MISSION_FOCUS_SEARCH, sortCards, type BoardFilter } from "../../lib/missionBoard";
import { inScope, moveCursor, pendingApprovals, splitZones, type Scope } from "../../lib/missionFocus";
import { enter, fade, spring } from "../../lib/motion";
import { setUnread, useUnread } from "../../lib/unread";
import { usePagePresent } from "../../layout/Pager";
import { AttentionZone } from "./AttentionZone";
import { DispatchModal } from "./DispatchModal";
import { MissionHeader } from "./MissionHeader";
import { QuickInspector } from "./QuickInspector";
import { decide, type CardActions, type DrawerTab } from "./shared";
import { StandbyList, type Density } from "./StandbyList";
import { useMissionKeys } from "./useMissionKeys";

const DENSITY_KEY = "oort.mission.density";
/** Sessions at rest loaded per page. */
const IDLE_PAGE = 20;
/** From this many pending approvals on, they can be approved together. */
const BATCH_MIN = 2;

function loadDensity(): Density {
  try {
    return localStorage.getItem(DENSITY_KEY) === "compact" ? "compact" : "standard";
  } catch {
    return "standard";
  }
}

const NO_FILTER: BoardFilter = { project: null, protocol: "all", query: "" };

/**
 * Mission Control (#199): every top-level Native, ACP and Codex app-server session, fed by a
 * single multiplexed SSE stream. What needs attention or is running sits on top; everything at
 * rest is one dense list below.
 */
export function MissionControlView({
  visible,
  onOpenMenu,
  onListChanged,
}: {
  visible: boolean;
  onOpenMenu?: () => void;
  /** Sessions were archived or deleted here. */
  onListChanged: () => void;
}) {
  const t = useT();
  const { tier, isPhone, isDesktop } = useViewport();
  const [idleLimit, setIdleLimit] = useState(IDLE_PAGE);
  const { board, connection, loaded } = useMissionBoard(visible, idleLimit);
  const projectList = useResource(projects.list);
  const unread = useUnread();
  const reduced = useReducedMotion();
  const now = useMinute();

  const [filter, setFilter] = useState<BoardFilter>(NO_FILTER);
  const [scope, setScope] = useState<Scope>("all");
  const [density, setDensity] = useState<Density>(loadDensity);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [cursor, setCursor] = useState<string | null>(null);
  // Archived or deleted here: gone at once, without waiting for the stream to say so.
  const [gone, setGone] = useState<ReadonlySet<string>>(new Set());
  const [inspect, setInspect] = useState<{ id: string; tab: DrawerTab } | null>(null);
  const [dispatching, setDispatching] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [toast, setToast] = useState<{ text: string; danger?: boolean } | null>(null);
  const [busy, setBusy] = useState(false);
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
      localStorage.setItem(DENSITY_KEY, density);
    } catch {
      // Storage is blocked; the choice lasts for this visit.
    }
  }, [density]);

  useEffect(() => {
    if (!toast) return;
    const h = window.setTimeout(() => setToast(null), 5000);
    return () => window.clearTimeout(h);
  }, [toast]);

  const all = useMemo(() => Object.values(board.cards).filter((c) => !gone.has(c.session_id)), [board.cards, gone]);
  const cards = useMemo(() => filterCards(all, filter), [all, filter]);
  const zones = useMemo(() => splitZones(sortCards(cards), now), [cards, now]);
  const rows = useMemo(() => zones.standby.filter((c) => inScope(c, scope)), [zones.standby, scope]);
  const approvals = useMemo(() => pendingApprovals(zones.active), [zones.active]);
  const projectPills = useMemo(() => boardProjects(all, projectList.data ?? []), [all, projectList.data]);
  const names = useMemo(() => new Map((projectList.data ?? []).map((p) => [p.id, p.name])), [projectList.data]);
  const projectName = useCallback((c: MissionSessionCard) => (c.project_id ? names.get(c.project_id) : undefined), [names]);
  const inspected = inspect ? board.cards[inspect.id] : undefined;
  // Only rows on screen count as selected: a filter never leaves hidden sessions in a bulk action.
  const picked = rows.filter((c) => selected.has(c.session_id)).map((c) => c.session_id);

  const onError = useCallback((text: string) => setToast({ text, danger: true }), []);
  const openChat = useCallback((id: string) => navigate("chat", id), []);
  const actions: CardActions = useMemo(
    () => ({ inspect: (id, tab = "activity") => setInspect({ id, tab }), openChat, onError }),
    [openChat, onError],
  );
  const closeDrawer = useCallback(() => setInspect(null), []);

  const runBatch = async () => {
    setBusy(true);
    try {
      const r = await missionControl.batchApprove(approvals);
      setToast({ text: t(r.rejected > 0 ? "mc.batchPartial" : "mc.batchDone", { approved: r.approved, rejected: r.rejected }) });
    } catch (e) {
      onError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  /** Archives or deletes the selected rows one by one; a failure keeps the rest selected. */
  const bulk = async (kind: "archive" | "delete") => {
    setConfirming(false);
    setBusy(true);
    const done: string[] = [];
    try {
      for (const id of picked) {
        if (kind === "archive") await sessions.patch(id, { archived: true });
        else {
          await sessions.remove(id);
          deleteDraft(id);
          setUnread(id, false);
        }
        done.push(id);
      }
      setToast({ text: t(kind === "archive" ? "mc.bulk.archived" : "mc.bulk.deleted", { count: done.length }) });
    } catch (e) {
      onError(errorText(e));
    } finally {
      setGone((g) => new Set([...g, ...done]));
      setSelected((s) => new Set([...s].filter((id) => !done.includes(id))));
      setBusy(false);
      if (done.length > 0) onListChanged();
    }
  };

  // On its way out the board is still drawn, but `A` must not approve anything any more.
  const present = usePagePresent();
  useMissionKeys(visible && present, {
    move: (step) => {
      const next = moveCursor(rows.map((c) => c.session_id), cursor, step);
      if (!next) return;
      setCursor(next);
      const row = document.querySelector<HTMLElement>(`[data-mc-row="${CSS.escape(next)}"]`);
      row?.focus({ preventScroll: true });
      row?.scrollIntoView({ block: "nearest" });
    },
    open: () => {
      if (cursor && rows.some((c) => c.session_id === cursor)) actions.inspect(cursor);
    },
    approveFirst: () => {
      const first = approvals[0];
      if (!first || busy) return;
      setBusy(true);
      decide(first.session_id, first, true)
        .then(() => setToast({ text: t("mc.approvedOne", { title: board.cards[first.session_id]?.title || t("mc.untitled") }) }))
        .catch((e) => onError(errorText(e)))
        .finally(() => setBusy(false));
    },
    clear: () => {
      if (selected.size > 0) setSelected(new Set());
      else {
        setCursor(null);
        (document.activeElement as HTMLElement | null)?.blur();
      }
    },
  });

  const counts = board.counts;
  const filtering = filter.project != null || filter.protocol !== "all" || filter.query.trim() !== "";
  const goneIdle = [...gone].filter((id) => board.cards[id]?.status === "idle").length;
  const loadedIdle = Object.values(board.cards).filter((c) => c.status === "idle").length;
  const more = counts?.has_more_idle ? Math.max(0, counts.idle - loadedIdle) : 0;
  // The server knows how many there are only for the whole, unfiltered list.
  const total = !filtering && scope === "all" ? Math.max(rows.length, rows.length + more - (more > 0 ? goneIdle : 0)) : rows.length;
  const batch =
    approvals.length >= BATCH_MIN ? (
      <button type="button" className="mc-btn outline" disabled={busy} title={t("mc.batchApproveHint")} onClick={runBatch}>
        <span className="mc-ok-icon">
          <DoneAllIcon size={15} />
        </span>
        {t("mc.batchApprove", { count: approvals.length })}
      </button>
    ) : null;

  return (
    <section className={`mission is-${tier}`} aria-label={t("mc.title")} hidden={!visible}>
      <MissionHeader
        tier={tier}
        connection={connection}
        quotas={board.quotas}
        kpis={filtering ? boardKpis(cards) : counts}
        filter={filter}
        onFilter={setFilter}
        projects={projectPills}
        searchRef={searchRef}
        batch={batch}
        onDispatch={() => setDispatching(true)}
        onOpenMenu={onOpenMenu}
      />

      <motion.div layoutScroll className="mc-scroll">
        <AnimatePresence mode="wait" initial={false}>
          {!loaded ? (
            <motion.p key="loading" className="mc-muted mc-empty" exit={{ opacity: 0 }} transition={fade}>
              {t("mc.drawer.loading")}
            </motion.p>
          ) : all.length === 0 && more === 0 ? (
            <motion.p key="empty" className="mc-muted mc-empty" variants={enter} initial="hidden" animate="shown" exit={{ opacity: 0 }}>
              {t("mc.empty")}
            </motion.p>
          ) : (
            <motion.div key="focus" className="mc-focus" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={fade}>
              <AttentionZone cards={zones.active} projectName={projectName} actions={actions} stacked={!isDesktop} batch={isPhone ? batch : undefined} />
              <StandbyList
                cards={rows}
                total={total}
                more={more}
                onMore={() => setIdleLimit((n) => n + IDLE_PAGE)}
                scope={scope}
                onScope={setScope}
                density={density}
                onDensity={setDensity}
                selected={selected}
                onSelected={setSelected}
                cursor={cursor}
                onCursor={setCursor}
                unread={unread}
                projectName={projectName}
                actions={actions}
                busy={busy}
                onArchive={() => bulk("archive")}
                onDelete={() => setConfirming(true)}
                stacked={!isDesktop}
                phone={isPhone}
                below={zones.active.map((c) => c.session_id).join()}
              />
            </motion.div>
          )}
        </AnimatePresence>
      </motion.div>

      <AnimatePresence>
        {toast && (
          <motion.div
            key={toast.text}
            className={`mc-toast ${toast.danger ? "danger" : ""}`}
            role="status"
            onClick={() => setToast(null)}
            initial={{ opacity: 0, y: 12, x: "-50%" }}
            animate={{ opacity: 1, y: 0, x: "-50%", transition: reduced ? { duration: 0 } : spring }}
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
            projectName={projectName(inspected)}
            tab={inspect.tab}
            onTab={(tab) => setInspect({ id: inspect.id, tab })}
            onClose={closeDrawer}
            openChat={openChat}
            onError={onError}
          />
        )}
      </AnimatePresence>
      <AnimatePresence>
        {confirming && (
          <ConfirmModal
            key="mc-confirm"
            title={t("mc.bulk.confirmTitle", { count: picked.length })}
            body={t("mc.bulk.confirmBody")}
            confirmLabel={t("mc.bulk.delete")}
            cancelLabel={t("mc.dispatch.cancel")}
            onConfirm={() => bulk("delete")}
            onClose={() => setConfirming(false)}
          />
        )}
      </AnimatePresence>
      <AnimatePresence>
        {dispatching && (
          <DispatchModal
            key="mc-dispatch"
            initialProject={filter.project}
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
