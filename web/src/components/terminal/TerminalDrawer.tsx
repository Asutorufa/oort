import { useCallback, useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { errorText, terminals } from "../../api";
import type { TerminalConfig, TerminalInfo } from "../../api/types";
import { PlusIcon, ShareIcon, XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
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
const MIN_HEIGHT = 140;
const DEFAULT_HEIGHT = 280;
/** Output sent to the chat at most (the tail of the recent output). */
const MAX_SEND_CHARS = 3600;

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

/**
 * The interactive terminal drawer docked under the chat (#107): tabs of PTY shells, one per
 * workspace root or SSH host, opened only by the user.
 */
export default function TerminalDrawer({
  sessionId,
  roots,
  compact,
  touch,
  onClose,
  onSendToChat,
}: {
  sessionId: string;
  roots: TerminalRoot[];
  /** Phone layout: a bottom sheet with a fixed height. */
  compact: boolean;
  /** Show the quick-key bar. */
  touch: boolean;
  onClose: () => void;
  /** Receives Markdown to quote in the composer. */
  onSendToChat: (markdown: string) => void;
}) {
  const t = useT();
  const [config, setConfig] = useState<TerminalConfig | null>(null);
  const [tabs, setTabs] = useState<TerminalInfo[]>([]);
  const [active, setActive] = useState<string | null>(null);
  const [states, setStates] = useState<Record<string, ConnState>>({});
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [menuOpen, setMenuOpen] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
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
        setTabs((cur) => [...cur, info]);
        setActive(info.term_id);
      } catch (e) {
        setError(errorText(e));
      }
    },
    [sessionId],
  );

  // Reattach to this chat's terminals, or open one in the primary root.
  useEffect(() => {
    let live = true;
    (async () => {
      try {
        const cfg = await terminals.config();
        if (!live) return;
        setConfig(cfg);
        if (!cfg.enabled) return;
        const list = await terminals.list(sessionId);
        if (!live) return;
        // Shells that exited while the drawer was closed are dropped, not reattached.
        for (const x of list) if (!x.running) void terminals.close(x.term_id).catch(() => {});
        const sorted = list.filter((x) => x.running).sort((a, b) => a.created_at_ms - b.created_at_ms);
        setTabs(sorted);
        if (sorted.length > 0) setActive(sorted[sorted.length - 1].term_id);
        else if (roots.length > 0) await open(null);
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

  const closeTab = async (termId: string) => {
    const next = tabs.filter((x) => x.term_id !== termId);
    setTabs(next);
    if (active === termId) setActive(next.length ? next[next.length - 1].term_id : null);
    await terminals.close(termId).catch(() => {});
  };

  const onState = useCallback((termId: string, s: ConnState) => {
    setStates((cur) => (cur[termId] === s ? cur : { ...cur, [termId]: s }));
  }, []);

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

  const disabled = config !== null && !config.enabled;
  const atLimit = config !== null && tabs.length >= config.max_per_session;
  const activeTab = tabs.find((x) => x.term_id === active) ?? null;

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
          {tabs.map((tab) => {
            const s = states[tab.term_id];
            const dot = s === "exited" || s === "closed" ? "off" : tab.kind === "ssh" ? "ssh" : "ok";
            return (
              <div
                key={tab.term_id}
                role="tab"
                tabIndex={0}
                aria-selected={tab.term_id === active}
                className={`term-tab ${tab.term_id === active ? "active" : ""}`}
                title={`${tab.program} · ${tab.cwd}`}
                onClick={() => setActive(tab.term_id)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    setActive(tab.term_id);
                  }
                }}
              >
                <span className={`term-dot ${dot}`} />
                <span className="term-tab-label">{tab.label}</span>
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
          {!disabled && roots.length > 0 && (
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
          {!compact && config && !notice && <span className="term-buffer">{t("term.buffer", { size: formatSize(config.scrollback_bytes) })}</span>}
          <button type="button" className="term-btn" onClick={() => void sendToChat()} disabled={!activeTab} title={t("term.sendToChatHint")}>
            <ShareIcon size={13} />
            <span>{t("term.sendToChat")}</span>
          </button>
          <button type="button" className="term-icon-btn" aria-label={t("term.closeDrawer")} title={t("term.closeDrawer")} onClick={onClose}>
            <XIcon size={14} />
          </button>
        </div>
      </div>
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
          />
        ))}
        {tabs.length === 0 && (
          <div className="term-empty">
            {loading ? t("term.connecting") : disabled ? t("term.disabled") : roots.length === 0 ? t("term.noWorkspace") : error ? null : t("term.empty")}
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
      {touch && activeTab && (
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
