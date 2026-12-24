/**
 * The Web Notification Center (#98): a popover that opens from the sidebar entry (or, with the
 * sidebar folded, from the header bell), and a full screen on phones.
 */
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { notifications as api, type NotificationFilter, type NotificationItem } from "../../api/notifications";
import { ArrowLeftIcon } from "../../brand/Icons";
import { useViewport } from "../../hooks/useViewport";
import { useT, type T } from "../../i18n";
import { notifyPermission, useNotifyPrefs } from "../../lib/desktopNotify";
import { agoUnit } from "../../lib/notifyCenter";
import { useToast } from "../common/Toast";
import { Fold, SegmentedControl } from "../ui";
import { closeCenter, openNotification, setFilter, useCenter } from "./store";

const SPRING = { type: "spring", stiffness: 520, damping: 36, mass: 0.7 } as const;

export function ago(t: T, at: number, now: number): string {
  const { unit, n } = agoUnit(at, now);
  return unit === "now" ? t("nc.ago.now") : t(`nc.ago.${unit}`, { n });
}

/** Re-renders every half minute, for relative times. */
function useNow() {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => window.clearInterval(timer);
  }, []);
  return now;
}

function DesktopStatus() {
  const t = useT();
  const prefs = useNotifyPrefs();
  const label =
    notifyPermission() === "denied" ? "nc.desktop.blocked" : !prefs.enabled ? "nc.desktop.off" : prefs.scope === "hidden" ? "nc.desktop.hidden" : "nc.desktop.background";
  return <span className="nc-foot-status mono">{t(label)}</span>;
}

const isPending = (n: NotificationItem) => n.event_type === "needs_approval" && n.resolved_at === null;
/** Read (and answered) items are one quiet line. */
const isQuiet = (n: NotificationItem) => n.is_read && !isPending(n);

function Card({ n, now }: { n: NotificationItem; now: number }) {
  const t = useT();
  const toast = useToast();
  const [busy, setBusy] = useState(false);
  const pending = isPending(n);
  const answer = async (approve: boolean) => {
    setBusy(true);
    try {
      await (approve ? api.approve(n.id) : api.deny(n.id));
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
    } finally {
      setBusy(false);
    }
  };
  const when = ago(t, n.created_at, now);
  if (isQuiet(n)) {
    const where = n.payload?.session_title;
    return (
      <div className="nc-card is-read">
        <div className="nc-read-main">
          <div className="nc-read-title">{n.title}</div>
          <div className="nc-read-meta mono">
            {[where, when, n.resolved_at ? t("nc.answered") : t("nc.read")].filter(Boolean).join(" · ")}
          </div>
        </div>
        {n.session_id && (
          <button type="button" className="nc-link" onClick={() => openNotification(n)}>
            {t("nc.openShort")}
          </button>
        )}
      </div>
    );
  }
  return (
    <div className={`nc-card ${pending ? "is-approval" : ""}`}>
      <div className="nc-card-head">
        <div className="nc-card-title">
          <span className={`nc-dot ${n.severity}`} aria-hidden="true" />
          <span className="nc-card-name">{n.title}</span>
        </div>
        <span className="nc-time mono">{when}</span>
      </div>
      {n.body && <p className={pending ? "nc-body mono" : "nc-body"}>{n.body}</p>}
      {(n.session_id || pending) && (
        <div className="nc-card-foot">
          {n.session_id ? (
            <button type="button" className="nc-link" onClick={() => openNotification(n)}>
              {t("nc.openSession")}
            </button>
          ) : (
            <span />
          )}
          {pending && (
            <div className="nc-actions">
              <button type="button" className="nc-deny" disabled={busy} onClick={() => void answer(false)}>
                {t("nc.deny")}
              </button>
              <button type="button" className="nc-approve" disabled={busy} onClick={() => void answer(true)}>
                {t("nc.approve")}
              </button>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function List() {
  const t = useT();
  const { items, filter, loaded } = useCenter();
  const now = useNow();
  const box = useRef<HTMLDivElement>(null);
  // Another tab starts at its top, where its lines fold.
  useLayoutEffect(() => {
    if (box.current) box.current.scrollTop = 0;
  }, [filter]);
  return (
    <div ref={box} className="nc-list">
      <AnimatePresence initial={false}>
        {items.map((n, i) => (
          // Read, it is another card: the full one folds away while the quiet line unfolds.
          <Fold key={isQuiet(n) ? `${n.id}-read` : n.id} far={i >= 12}>
            <Card n={n} now={now} />
          </Fold>
        ))}
        {loaded && items.length === 0 && (
          <Fold key={`empty-${filter}`}>
            <div className="nc-empty">{t(`nc.empty.${filter}`)}</div>
          </Fold>
        )}
      </AnimatePresence>
    </div>
  );
}

function Tabs() {
  const t = useT();
  const { filter, counts } = useCenter();
  return (
    <SegmentedControl<NotificationFilter>
      full
      size="sm"
      className="nc-tabs"
      ariaLabel={t("nc.title")}
      value={filter}
      onChange={setFilter}
      options={[
        { value: "all", label: t("nc.tab.all", { count: counts.all }) },
        { value: "unread", label: t("nc.tab.unread", { count: counts.unread }) },
        { value: "approval", label: t("nc.tab.approval", { count: counts.approval }) },
      ]}
    />
  );
}

function useActions() {
  const toast = useToast();
  const run = (f: () => Promise<unknown>) => void f().catch((e) => toast(e instanceof Error ? e.message : String(e), "error"));
  return { readAll: () => run(api.readAll), clearRead: () => run(api.clearRead) };
}

/** Phones: a screen of its own. */
function MobileCenter() {
  const t = useT();
  const { counts, live } = useCenter();
  const { readAll, clearRead } = useActions();
  const reduced = useReducedMotion();
  return (
    <motion.section
      className="nc-screen"
      role="dialog"
      aria-modal="true"
      aria-label={t("nc.title")}
      initial={reduced ? { opacity: 0 } : { x: "100%" }}
      animate={reduced ? { opacity: 1 } : { x: 0 }}
      exit={reduced ? { opacity: 0 } : { x: "100%" }}
      transition={reduced ? { duration: 0 } : SPRING}
    >
      <header className="nc-screen-bar">
        <div className="nc-screen-title">
          <button type="button" className="insp-icon" aria-label={t("nc.back")} onClick={closeCenter}>
            <ArrowLeftIcon size={16} />
          </button>
          <h1>{t("nc.title")}</h1>
          {counts.unread > 0 && <span className="nc-count mono">{counts.unread}</span>}
        </div>
        <button type="button" className="nc-primary-link" onClick={readAll}>
          {t("nc.markAllRead")}
        </button>
      </header>
      <div className="nc-screen-tabs">
        <Tabs />
      </div>
      <div className="nc-screen-body">
        <List />
      </div>
      <footer className="nc-foot">
        <span className={`nc-live mono ${live ? "" : "off"}`}>{live ? t("nc.liveInbox") : t("nc.offline")}</span>
        <button type="button" className="nc-quiet-link" onClick={clearRead}>
          {t("nc.clearRead")}
        </button>
      </footer>
    </motion.section>
  );
}

export function NotificationCenter() {
  const t = useT();
  const { open, anchor, counts, live } = useCenter();
  const { isPhone } = useViewport();
  const { readAll, clearRead } = useActions();
  const reduced = useReducedMotion();
  const box = useRef<HTMLElement>(null);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: PointerEvent) => {
      const target = e.target as Element;
      if (box.current?.contains(target) || target.closest?.(".nc-trigger, .toast, .pop")) return;
      if (!isPhone) closeCenter();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      closeCenter();
    };
    document.addEventListener("pointerdown", onDown);
    window.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("pointerdown", onDown);
      window.removeEventListener("keydown", onKey, true);
    };
  }, [open, isPhone]);

  if (isPhone) return <AnimatePresence>{open && <MobileCenter key="nc-screen" />}</AnimatePresence>;

  // Beside the trigger. From the header bell it grows downwards; from the folded rail's bell at
  // the bottom it grows upwards. Either way it is kept above the composer.
  const r = anchor;
  const dock = document.querySelector(".view .dock")?.getBoundingClientRect();
  const left = (r?.right ?? 256) + 12;
  const overlapsDock = dock && dock.left < left + 420 && dock.right > left;
  const floor = overlapsDock ? dock.top - 8 : window.innerHeight - 12;
  const fromTop = !!r && r.top < window.innerHeight / 2;
  const edge = Math.min(r?.bottom ?? window.innerHeight - 96, floor);
  const style: CSSProperties = fromTop
    ? { left, top: r.top, maxHeight: Math.max(240, floor - r.top), transformOrigin: "top left" }
    : { left, bottom: Math.max(12, window.innerHeight - edge), maxHeight: Math.max(240, edge - 16), transformOrigin: "bottom left" };
  const offset = 8;
  return (
    <AnimatePresence>
      {open && (
        <motion.section
          key="nc-popover"
          ref={box}
          className="nc-popover"
          role="dialog"
          aria-label={t("nc.title")}
          style={style}
          initial={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.96, y: offset }}
          animate={{ opacity: 1, scale: 1, y: 0 }}
          exit={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.97, y: offset / 2, transition: { duration: 0.12 } }}
          transition={reduced ? { duration: 0 } : SPRING}
        >
          <div className="nc-head">
            <div className="nc-head-row">
              <div className="nc-head-title">
                <h2>{t("nc.title")}</h2>
                {counts.unread > 0 && <span className="nc-count mono">{t("nc.unreadCount", { count: counts.unread })}</span>}
              </div>
              <span className={`nc-live mono ${live ? "" : "off"}`}>{live ? t("nc.live") : t("nc.offline")}</span>
            </div>
            <Tabs />
          </div>
          <List />
          <footer className="nc-foot">
            <DesktopStatus />
            <div className="nc-foot-actions">
              <button type="button" className="nc-quiet-link" onClick={clearRead}>
                {t("nc.clearRead")}
              </button>
              <button type="button" className="nc-primary-link" onClick={readAll}>
                {t("nc.markAllRead")}
              </button>
            </div>
          </footer>
        </motion.section>
      )}
    </AnimatePresence>
  );
}
