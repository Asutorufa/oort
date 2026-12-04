import { useCallback, useEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { errorText, terminals } from "../../api";
import type { TerminalConfig, TerminalInfo } from "../../api/types";
import { BotIcon, LockIcon, LockOpenIcon, PlusIcon, ShareIcon, StopIcon, TerminalIcon, XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { moveId, orderTabs } from "../../lib/tabOrder";
import { Popover } from "../ui";
import { TerminalPane, type ConnState, type TerminalPaneHandle } from "./TerminalPane";

/** A workspace root a terminal can open in. */
export interface TerminalRoot {
  /** Alias sent to the server ("" = primary root). */
  alias: string;
  label: string;
  ssh: boolean;
}

const HEIGHT_KEY = "oort.terminal.height";
const ORDER_KEY = (sessionId: string) => `oort.terminal.order.${sessionId}`;
/** How far a mouse moves before a press on a tab becomes a drag. */
const DRAG_SLOP = 5;

function readOrder(sessionId: string): string[] {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(ORDER_KEY(sessionId)) ?? "[]");
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}
const MIN_HEIGHT = 140;
const DEFAULT_HEIGHT = 280;
/** Output sent to the chat at most (the tail of the recent output). */
const MAX_SEND_CHARS = 3600;
/** Idle threshold before showing the "Waiting for input?" hint on locked command PTYs. */
const IDLE_INPUT_HINT_MS = 10_000;

/** Escape, Tab, Ctrl+C and the arrows, for touch keyboards that lack them. */
const QUICK_KEYS: { label: string; data: string }[] = [
  { label: "Esc", data: "\x1b" },
  { label: "Tab", data: "\t" },
  { label: "Ctrl+C", data: "\x03" },
  { label: "↑", data: "\x1b[A" },
  { label: "↓", data: "\x1b[B" },
];

function formatSize(n: number): string {
  return n >= 1024 ? `${Math.round(n / 1024)} KiB` : `${n} B`;
}

function tailForChat(text: string): string {
  const trimmed = text.replace(/\s+$/, "");
  if (trimmed.length <= MAX_SEND_CHARS) return trimmed;
  const cut = trimmed.slice(-MAX_SEND_CHARS);
  const nl = cut.indexOf("\n");
  return nl >= 0 ? cut.slice(nl + 1) : cut;
}

function isAgentTab(tab: TerminalInfo): boolean {
  return tab.origin === "command" || tab.origin === "acp";
}

function tabDisplayLabel(tab: TerminalInfo): string {
  if (tab.origin === "acp") return `${tab.label} (acp)`;
  if (tab.origin === "command") return `${tab.label} (cmd)`;
  return tab.label;
}

/**
 * The unified interactive terminal drawer docked under the chat (#107, #127):
 * hosts user-opened PTY shells alongside managed agent Command PTYs (native `run_command` and
 * ACP `terminal/*`) with read-only default, Take over, and per-command Stop.
 */
export default function TerminalDrawer({
  sessionId,
  roots,
  compact,
  touch,
  focusTermId,
  onFocusHandled,
  liveTerminals,
  onClose,
  onSendToChat,
}: {
  sessionId: string;
  roots: TerminalRoot[];
  /** Phone layout: a bottom sheet with a fixed height. */
  compact: boolean;
  /** Show the quick-key bar. */
  touch: boolean;
  /** When set, focus this tab (e.g. clicked "Open in Terminal" from a tool card). */
  focusTermId?: string | null;
  onFocusHandled?: () => void;
  /** Live terminal list streamed from SSE `terminal_updated` events. */
  liveTerminals?: TerminalInfo[];
  onClose: () => void;
  /** Receives Markdown to quote in the composer. */
  onSendToChat: (markdown: string) => void;
}) {
  const t = useT();
  const [config, setConfig] = useState<TerminalConfig | null>(null);
  const [tabs, setTabs] = useState<TerminalInfo[]>([]);
  // The order the user dragged the tabs into; tabs it does not name follow by creation.
  const [order, setOrder] = useState<string[]>(() => readOrder(sessionId));
  const [dragging, setDragging] = useState<string | null>(null);
  const drag = useRef<{ id: string; x: number; moved: boolean } | null>(null);
  const tabEls = useRef(new Map<string, HTMLDivElement>());
  const [active, setActive] = useState<string | null>(null);
  const [states, setStates] = useState<Record<string, ConnState>>({});
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [menuOpen, setMenuOpen] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [busyAction, setBusyAction] = useState(false);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const addRef = useRef<HTMLButtonElement>(null);
  const panes = useRef(new Map<string, TerminalPaneHandle>());
  const [height, setHeight] = useState(() => {
    const saved = Number(localStorage.getItem(HEIGHT_KEY));
    return Number.isFinite(saved) && saved >= MIN_HEIGHT ? saved : DEFAULT_HEIGHT;
  });

  const open = useCallback(
    async (root: TerminalRoot | null) => {
      setError(null);
      try {
        const info = await terminals.open(sessionId, root?.alias ?? null, 100, 24);
        setTabs((cur) => (cur.some((x) => x.term_id === info.term_id) ? cur : [...cur, info]));
        setActive(info.term_id);
      } catch (e) {
        setError(errorText(e));
      }
    },
    [sessionId],
  );

  // Reattach to this chat's terminals (shells + managed agent command tabs), or open a shell.
  useEffect(() => {
    let live = true;
    (async () => {
      try {
        const cfg = await terminals.config();
        if (!live) return;
        setConfig(cfg);
        const list = await terminals.list(sessionId);
        if (!live) return;
        // User shells that exited while the drawer was closed are dropped; exited agent tabs stay inspectable.
        for (const x of list) {
          if (!x.running && !isAgentTab(x)) void terminals.close(x.term_id).catch(() => {});
        }
        const kept = list
          .filter((x) => x.running || isAgentTab(x))
          .sort((a, b) => a.created_at_ms - b.created_at_ms);
        setTabs(kept);
        if (focusTermId && kept.some((x) => x.term_id === focusTermId)) {
          setActive(focusTermId);
          onFocusHandled?.();
        } else if (kept.length > 0) {
          setActive(kept[kept.length - 1].term_id);
        } else if (roots.length > 0) {
          await open(null);
        }
      } catch (e) {
        if (live) setError(errorText(e));
      } finally {
        if (live) setLoading(false);
      }
    })();
    return () => {
      live = false;
    };
    // Only when the chat changes: `roots` and `open` are recreated on every render.
  }, [sessionId]); // eslint-disable-line react-hooks/exhaustive-deps

  // Merge real-time SSE terminal updates into tabs without polling.
  useEffect(() => {
    if (!liveTerminals) return;
    setTabs((cur) => {
      const liveIds = new Set(liveTerminals.map((x) => x.term_id));
      const merged = new Map<string, TerminalInfo>();
      // Keep locally opened tabs that might not have echoed yet if still running,
      // and replace/add all authoritative server entries.
      for (const x of cur) {
        if (liveIds.has(x.term_id)) merged.set(x.term_id, x);
      }
      for (const x of liveTerminals) {
        if (x.running || isAgentTab(x)) merged.set(x.term_id, x);
      }
      const next = Array.from(merged.values()).sort((a, b) => a.created_at_ms - b.created_at_ms);
      return next;
    });
  }, [liveTerminals]);

  // Honor focusTermId when clicking "Open in Terminal" from a chat tool card.
  useEffect(() => {
    if (!focusTermId) return;
    if (tabs.some((x) => x.term_id === focusTermId)) {
      setActive(focusTermId);
      onFocusHandled?.();
    }
  }, [focusTermId, tabs, onFocusHandled]);

  // Tick once per second while an active agent tab is running & locked to surface "Waiting for input?".
  useEffect(() => setOrder(readOrder(sessionId)), [sessionId]);
  const shown = useMemo(() => orderTabs(tabs, order), [tabs, order]);
  const reorder = (ids: string[]) => {
    setOrder(ids);
    try {
      localStorage.setItem(ORDER_KEY(sessionId), JSON.stringify(ids));
    } catch {
      // Unsaved, the order still holds until the drawer closes.
    }
  };
  const ids = shown.map((x) => x.term_id);
  const moveTab = (id: string, to: number) => {
    const next = moveId(ids, id, to);
    if (next !== ids) reorder(next);
  };

  // Mouse and pen drag; a finger keeps scrolling the strip.
  const dragStart = (e: ReactPointerEvent<HTMLDivElement>, id: string) => {
    if (e.button !== 0 || e.pointerType === "touch" || (e.target as Element).closest(".term-tab-close")) return;
    drag.current = { id, x: e.clientX, moved: false };
    e.currentTarget.setPointerCapture(e.pointerId);
  };
  const dragMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d || (!d.moved && Math.abs(e.clientX - d.x) < DRAG_SLOP)) return;
    if (!d.moved) {
      d.moved = true;
      setDragging(d.id);
    }
    // The slot is the number of other tabs whose middle lies left of the pointer.
    const to = ids
      .filter((x) => x !== d.id)
      .filter((x) => {
        const r = tabEls.current.get(x)?.getBoundingClientRect();
        return r && e.clientX > r.left + r.width / 2;
      }).length;
    moveTab(d.id, to);
  };
  const dragEnd = () => {
    drag.current = null;
    setDragging(null);
  };

  const activeTab = tabs.find((x) => x.term_id === active) ?? null;
  const activeIsAgent = activeTab ? isAgentTab(activeTab) : false;
  const activeRunning = activeTab ? activeTab.running && states[activeTab.term_id] !== "exited" : false;

  useEffect(() => {
    if (!activeIsAgent || !activeRunning || !activeTab?.interactive_lock) return;
    setNowMs(Date.now());
    const timer = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [activeIsAgent, activeRunning, activeTab?.interactive_lock]);

  const closeTab = async (termId: string) => {
    const next = tabs.filter((x) => x.term_id !== termId);
    setTabs(next);
    if (active === termId) setActive(next.length ? next[next.length - 1].term_id : null);
    await terminals.close(termId).catch(() => {});
  };

  const onState = useCallback((termId: string, s: ConnState, exitCode?: number | null) => {
    setStates((cur) => (cur[termId] === s ? cur : { ...cur, [termId]: s }));
    if (s === "exited") {
      setTabs((cur) =>
        cur.map((x) =>
          x.term_id === termId
            ? { ...x, running: false, status: "exited", exit_code: exitCode ?? x.exit_code }
            : x,
        ),
      );
    }
  }, []);

  const onLockChange = useCallback((termId: string, locked: boolean) => {
    setTabs((cur) => cur.map((x) => (x.term_id === termId ? { ...x, interactive_lock: locked } : x)));
  }, []);

  const toggleTakeover = async () => {
    if (!activeTab || busyAction) return;
    setBusyAction(true);
    setError(null);
    try {
      const updated = await terminals.takeover(activeTab.term_id, !activeTab.interactive_lock);
      setTabs((cur) => cur.map((x) => (x.term_id === updated.term_id ? updated : x)));
      if (!updated.interactive_lock) {
        panes.current.get(updated.term_id)?.focus();
      }
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusyAction(false);
    }
  };

  const stopCommand = async () => {
    if (!activeTab || busyAction) return;
    setBusyAction(true);
    setError(null);
    try {
      const updated = await terminals.kill(activeTab.term_id);
      setTabs((cur) => cur.map((x) => (x.term_id === updated.term_id ? updated : x)));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusyAction(false);
    }
  };

  const sendToChat = async () => {
    if (!active) return;
    const pane = panes.current.get(active);
    let text = pane?.selection() ?? "";
    if (!text.trim()) {
      try {
        text = (await terminals.buffer(active)).text;
      } catch (e) {
        setError(errorText(e));
        return;
      }
    }
    const body = tailForChat(text);
    if (!body.trim()) {
      flash(t("term.nothingToSend"));
      return;
    }
    const tab = tabs.find((x) => x.term_id === active);
    const fence = body.includes("```") ? "````" : "```";
    onSendToChat(`${tab ? `${tab.label}\n` : ""}${fence}console\n${body}\n${fence}`);
    flash(t("term.sent"));
  };

  const flash = (msg: string) => {
    setNotice(msg);
    window.setTimeout(() => setNotice((cur) => (cur === msg ? null : cur)), 2200);
  };

  const startResize = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const startY = e.clientY;
    const startH = height;
    let last = startH;
    const onMove = (ev: PointerEvent) => {
      const max = Math.max(MIN_HEIGHT, window.innerHeight * 0.75);
      last = Math.min(max, Math.max(MIN_HEIGHT, startH + (startY - ev.clientY)));
      setHeight(last);
    };
    const onUp = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      localStorage.setItem(HEIGHT_KEY, String(Math.round(last)));
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  };

  const onAdd = () => {
    if (roots.length > 1) setMenuOpen((o) => !o);
    else void open(roots[0] ?? null);
  };

  const shellCount = tabs.filter((x) => !isAgentTab(x)).length;
  const atLimit = config !== null && shellCount >= config.max_per_session;
  const idleWaiting =
    activeIsAgent &&
    activeRunning &&
    !!activeTab?.interactive_lock &&
    nowMs - (activeTab.last_output_at_ms || activeTab.created_at_ms) >= IDLE_INPUT_HINT_MS;

  return (
    <section
      className={`term-drawer ${compact ? "compact" : ""}`}
      style={compact ? undefined : { height }}
      aria-label={t("term.title")}
    >
      {!compact && (
        <div
          className="term-resize"
          role="separator"
          aria-orientation="horizontal"
          aria-label={t("term.resize")}
          onPointerDown={startResize}
        />
      )}
      <div className="term-bar">
        <div className="term-tabs" role="tablist" aria-label={t("term.title")}>
          {shown.map((tab, index) => {
            const s = states[tab.term_id];
            const agent = isAgentTab(tab);
            const running = tab.running && s !== "exited" && s !== "closed";
            const dot = !running ? "off" : agent ? "warn" : tab.kind === "ssh" ? "ssh" : "ok";
            return (
              <div
                key={tab.term_id}
                role="tab"
                tabIndex={0}
                aria-selected={tab.term_id === active}
                ref={(el) => {
                  if (el) tabEls.current.set(tab.term_id, el);
                  else tabEls.current.delete(tab.term_id);
                }}
                className={`term-tab ${tab.term_id === active ? "active" : ""} ${agent ? "agent" : ""} ${dragging === tab.term_id ? "dragging" : ""}`}
                title={tab.command ? `${tab.command} · ${tab.cwd}` : `${tab.program} · ${tab.cwd}`}
                onClick={() => setActive(tab.term_id)}
                onPointerDown={(e) => dragStart(e, tab.term_id)}
                onPointerMove={dragMove}
                onPointerUp={dragEnd}
                onPointerCancel={dragEnd}
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    setActive(tab.term_id);
                  } else if (e.altKey && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
                    // Alt+←/→ moves the focused tab, the keyboard way to reorder.
                    e.preventDefault();
                    moveTab(tab.term_id, index + (e.key === "ArrowLeft" ? -1 : 1));
                  }
                }}
              >
                {agent ? (
                  <span className="term-tab-icon"><BotIcon size={13} /></span>
                ) : (
                  <span className="term-tab-icon"><TerminalIcon size={13} /></span>
                )}
                <span className="term-tab-label">{tabDisplayLabel(tab)}</span>
                {agent && !running && tab.exit_code != null ? (
                  <span className={`term-exit-pill ${tab.exit_code === 0 ? "ok" : "err"}`}>
                    {tab.exit_code}
                  </span>
                ) : (
                  <span className={`term-dot ${dot}`} />
                )}
                <button
                  type="button"
                  className="term-tab-close"
                  aria-label={t("term.closeTab", { name: tab.label })}
                  onClick={(e) => {
                    e.stopPropagation();
                    void closeTab(tab.term_id);
                  }}
                >
                  <XIcon size={11} />
                </button>
              </div>
            );
          })}
          {roots.length > 0 && (
            <button
              ref={addRef}
              type="button"
              className="term-icon-btn"
              aria-label={t("term.newTab")}
              title={atLimit ? undefined : t("term.newTab")}
              aria-haspopup={roots.length > 1 ? "menu" : undefined}
              aria-expanded={roots.length > 1 ? menuOpen : undefined}
              disabled={atLimit}
              onClick={onAdd}
            >
              <PlusIcon size={14} />
            </button>
          )}
          <Popover anchor={addRef} open={menuOpen} onClose={() => setMenuOpen(false)} placement="top" align="start" className="menu-pop" role="menu">
            <div className="menu-list">
              <div className="menu-item disabled">
                <span className="menu-item-label">{t("term.openIn")}</span>
              </div>
              {roots.map((r) => (
                <button
                  key={r.alias || "primary"}
                  type="button"
                  role="menuitem"
                  className="menu-item"
                  onClick={() => {
                    setMenuOpen(false);
                    void open(r);
                  }}
                >
                  <span className={`term-dot ${r.ssh ? "ssh" : "ok"}`} />
                  <span className="menu-item-label">{r.label}</span>
                  {r.ssh && <span className="term-ssh-badge">SSH</span>}
                </button>
              ))}
            </div>
          </Popover>
        </div>
        <div className="term-actions">
          {notice && (
            <span className="term-notice" role="status">
              {notice}
            </span>
          )}
          {activeIsAgent && activeRunning && activeTab && (
            <>
              <button
                type="button"
                className={`term-btn ${activeTab.interactive_lock ? "primary" : ""}`}
                disabled={busyAction}
                onClick={() => void toggleTakeover()}
              >
                {activeTab.interactive_lock ? <LockOpenIcon size={12} /> : <LockIcon size={12} />}
                <span>{activeTab.interactive_lock ? t("term.takeover") : t("term.releaseLock")}</span>
              </button>
              <button
                type="button"
                className="term-btn danger"
                disabled={busyAction}
                onClick={() => void stopCommand()}
              >
                <StopIcon size={11} />
                <span>{t("term.stop")}</span>
              </button>
            </>
          )}
          {!compact && !activeIsAgent && config && !notice && (
            <span className="term-buffer">{t("term.buffer", { size: formatSize(config.scrollback_bytes) })}</span>
          )}
          <button type="button" className="term-btn" onClick={() => void sendToChat()} disabled={!activeTab} title={t("term.sendToChatHint")}>
            <ShareIcon size={13} />
            {!compact && <span>{t("term.sendToChat")}</span>}
          </button>
          <button type="button" className="term-icon-btn" aria-label={t("term.closeDrawer")} title={t("term.closeDrawer")} onClick={onClose}>
            <XIcon size={14} />
          </button>
        </div>
      </div>
      {activeIsAgent && activeTab && activeRunning && (
        <div className={`term-banner ${activeTab.interactive_lock ? (idleWaiting ? "warn" : "locked") : "unlocked"}`} role="status">
          <span className="term-banner-text">
            {activeTab.interactive_lock
              ? idleWaiting
                ? t("term.waitingForInputBanner")
                : t("term.readOnlyBanner")
              : t("term.takeoverActiveBanner")}
          </span>
          <span className="term-banner-meta">
            {activeTab.term_id}
            {activeTab.sandbox_driver ? ` · ${activeTab.sandbox_driver}` : ""}
          </span>
        </div>
      )}
      <div className="term-body">
        {tabs.map((tab) => (
          <TerminalPane
            key={tab.term_id}
            ref={(h) => {
              if (h) panes.current.set(tab.term_id, h);
              else panes.current.delete(tab.term_id);
            }}
            info={tab}
            active={tab.term_id === active}
            onState={onState}
            onLockChange={onLockChange}
          />
        ))}
        {tabs.length === 0 && (
          <div className="term-empty">
            {loading ? t("term.connecting") : roots.length === 0 ? t("term.noWorkspace") : error ? null : t("term.empty")}
          </div>
        )}
        {error && (
          <div className="term-error" role="alert">
            <span>{error}</span>
            <button type="button" className="term-icon-btn" aria-label={t("common.close")} onClick={() => setError(null)}>
              <XIcon size={12} />
            </button>
          </div>
        )}
      </div>
      {touch && activeTab && !activeTab.interactive_lock && (
        <div className="term-keys" role="toolbar" aria-label={t("term.quickKeys")}>
          {QUICK_KEYS.map((k) => (
            <button
              key={k.label}
              type="button"
              className="term-key"
              // Keep focus (and the on-screen keyboard) in the terminal.
              onPointerDown={(e) => e.preventDefault()}
              onClick={() => {
                const pane = active ? panes.current.get(active) : undefined;
                pane?.send(k.data);
                pane?.focus();
              }}
            >
              {k.label}
            </button>
          ))}
        </div>
      )}
    </section>
  );
}
