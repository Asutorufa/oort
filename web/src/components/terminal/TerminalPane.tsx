import { FitAddon } from "@xterm/addon-fit";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { WebglAddon } from "@xterm/addon-webgl";
import { Terminal, type ITheme } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { forwardRef, useCallback, useEffect, useImperativeHandle, useRef, useState } from "react";
import { terminals } from "../../api";
import type { TerminalInfo } from "../../api/types";
import { useT } from "../../i18n";
import { applyNoAutofill } from "../../lib/noAutofill";
import { clipboardKeyAction, isMacPlatform } from "./clipboardKeys";
import { cursorColor } from "./cursorColor";
import { token, useTheme, type ThemeName } from "../../theme/ThemeProvider";

export interface TerminalPaneHandle {
  /** The selected text, if any. */
  selection: () => string;
  /** Types into the shell as if from the keyboard (ignored while interactive_lock is true). */
  send: (data: string) => void;
  focus: () => void;
  /** Refit xterm to its current container and sync cols/rows to the server PTY. */
  fit: () => void;
}

export type ConnState = "connecting" | "open" | "closed" | "exited";

/** The viewport always stays dark (as in the design); accents follow the app theme. */
function xtermTheme(theme: ThemeName): ITheme {
  const css = (name: string, fallback: string) => token(name, undefined, theme) || fallback;
  const background = "#141416";
  const foreground = "#f4f4f5";
  return {
    background,
    foreground,
    cursor: cursorColor(css("--accent", "#5FA987"), background, foreground),
    cursorAccent: background,
    selectionBackground: "rgba(140, 203, 175, 0.32)",
    black: "#2a2a30",
    red: "#e5636a",
    green: "#5fa987",
    yellow: "#d8a657",
    blue: "#6aa0e6",
    magenta: "#c38ae0",
    cyan: "#5ec0c4",
    white: "#d4d4d8",
    brightBlack: "#7a7a82",
    brightRed: "#f08a8f",
    brightGreen: "#8ccbaf",
    brightYellow: "#ecc27d",
    brightBlue: "#92bbf2",
    brightMagenta: "#dcaef0",
    brightCyan: "#8ad9dc",
    brightWhite: "#f4f4f5",
  };
}

const encoder = new TextEncoder();

/** Cached probe: true only when the browser has hardware-accelerated WebGL2 (avoids slow SwiftShader/llvmpipe). */
let webgl2Supported: boolean | null = null;
function hasHardwareWebGL2(): boolean {
  if (webgl2Supported !== null) return webgl2Supported;
  try {
    const canvas = document.createElement("canvas");
    const gl = canvas.getContext("webgl2", { failIfMajorPerformanceCaveat: true });
    if (!gl) {
      webgl2Supported = false;
      return false;
    }
    gl.getExtension("WEBGL_lose_context")?.loseContext();
    webgl2Supported = true;
    return true;
  } catch {
    webgl2Supported = false;
    return false;
  }
}

/**
 * One xterm.js terminal bound to a server PTY over a WebSocket. Stays mounted while its tab is
 * hidden, so switching tabs keeps the screen; a reconnect replays the server's recent output.
 */
export const TerminalPane = forwardRef<
  TerminalPaneHandle,
  {
    info: TerminalInfo;
    active: boolean;
    onState?: (termId: string, state: ConnState, exitCode?: number | null) => void;
    onSize?: (termId: string, cols: number, rows: number) => void;
    onLockChange?: (termId: string, locked: boolean) => void;
  }
>(function TerminalPane({ info, active, onState, onSize, onLockChange }, ref) {
  const t = useT();
  const { theme, mode } = useTheme();
  const themeRef = useRef(theme);
  themeRef.current = theme;
  const host = useRef<HTMLDivElement>(null);
  const term = useRef<Terminal | null>(null);
  const fit = useRef<FitAddon | null>(null);
  const ws = useRef<WebSocket | null>(null);
  const lockedRef = useRef(info.interactive_lock);
  lockedRef.current = info.interactive_lock;

  const [state, setState] = useState<ConnState>(info.running ? "connecting" : "exited");
  const [exitCode, setExitCode] = useState<number | null>(info.exit_code ?? null);
  const [attempt, setAttempt] = useState(0);
  const [size, setSize] = useState({ cols: info.cols, rows: info.rows });
  const termId = info.term_id;

  const report = useRef({ onState, onSize, onLockChange });
  report.current = { onState, onSize, onLockChange };
  const changeState = useCallback(
    (s: ConnState, code?: number | null) => {
      setState(s);
      report.current.onState?.(termId, s, code);
    },
    [termId],
  );

  const sendRaw = useCallback((data: string) => {
    if (lockedRef.current) return;
    const sock = ws.current;
    if (sock?.readyState === WebSocket.OPEN) sock.send(encoder.encode(data));
  }, []);

  const sendResize = useCallback(() => {
    const x = term.current;
    const sock = ws.current;
    if (!x) return;
    setSize((cur) => (cur.cols === x.cols && cur.rows === x.rows ? cur : { cols: x.cols, rows: x.rows }));
    report.current.onSize?.(termId, x.cols, x.rows);
    if (sock?.readyState === WebSocket.OPEN) sock.send(JSON.stringify({ type: "resize", cols: x.cols, rows: x.rows }));
  }, [termId]);

  useImperativeHandle(
    ref,
    () => ({
      selection: () => term.current?.getSelection() ?? "",
      send: sendRaw,
      focus: () => term.current?.focus(),
      fit: () => {
        const el = host.current;
        if (!el || !el.offsetParent) return;
        try {
          fit.current?.fit();
        } catch {
          return;
        }
        sendResize();
      },
    }),
    [sendRaw, sendResize],
  );

  // The xterm instance lives as long as the pane.
  useEffect(() => {
    const el = host.current;
    if (!el) return;
    const x = new Terminal({
      fontFamily: getComputedStyle(document.documentElement).getPropertyValue("--mono").trim() || "monospace",
      fontSize: 12.5,
      lineHeight: 1.2,
      cursorBlink: !lockedRef.current,
      // A block fills the whole cell, line spacing included, and looks oversized.
      cursorStyle: "bar",
      cursorWidth: 2,
      scrollback: 5000,
      allowTransparency: false,
      theme: xtermTheme(themeRef.current),
    });
    const f = new FitAddon();
    x.loadAddon(f);
    x.loadAddon(new WebLinksAddon((_e, uri) => window.open(uri, "_blank", "noopener,noreferrer")));
    x.open(el);
    applyNoAutofill(el.querySelector("textarea"));
    term.current = x;
    fit.current = f;
    // Clipboard keys on Windows/Linux (#227); macOS keeps its native Cmd+C / Cmd+V.
    const mac = isMacPlatform();
    x.attachCustomKeyEventHandler((ev) => {
      const action = clipboardKeyAction(ev, mac, x.hasSelection());
      switch (action) {
        case null:
          return true;
        case "copy": {
          // Not prevented: the native `copy` event that follows is filled by xterm too, which
          // covers pages where the async clipboard API is unavailable (plain HTTP).
          void navigator.clipboard?.writeText(x.getSelection()).catch(() => undefined);
          window.setTimeout(() => x.clearSelection(), 0);
          return false;
        }
        case "swallow":
          return false;
        case "paste-native":
          // xterm skips the key, so no `^V`; the browser's `paste` event brings the text
          // (bracketed paste included). `sendRaw` drops it under interactive_lock.
          return false;
        case "paste-read":
          // Some browsers paste on Ctrl+Shift+V too: prevent that so the text comes once.
          ev.preventDefault();
          if (!lockedRef.current) {
            void navigator.clipboard
              ?.readText()
              .then((text) => {
                if (text && !lockedRef.current) x.paste(text);
              })
              .catch(() => undefined);
          }
          return false;
      }
    });
    const onData = x.onData((d) => sendRaw(d));
    const onBinary = x.onBinary((d) => {
      if (lockedRef.current) return;
      const sock = ws.current;
      if (sock?.readyState !== WebSocket.OPEN) return;
      const bytes = new Uint8Array(d.length);
      for (let i = 0; i < d.length; i++) bytes[i] = d.charCodeAt(i) & 0xff;
      sock.send(bytes);
    });
    let pending = 0;
    const ro = new ResizeObserver(() => {
      window.cancelAnimationFrame(pending);
      pending = window.requestAnimationFrame(() => {
        if (!el.offsetParent) return; // hidden tab
        try {
          f.fit();
        } catch {
          return;
        }
        sendResize();
      });
    });
    ro.observe(el);
    return () => {
      ro.disconnect();
      window.cancelAnimationFrame(pending);
      onData.dispose();
      onBinary.dispose();
      x.dispose();
      term.current = null;
      fit.current = null;
    };
  }, [sendRaw, sendResize]);

  // Live theme & cursor blink sync with app & lock state.
  useEffect(() => {
    if (term.current) {
      term.current.options.theme = xtermTheme(theme);
      term.current.options.cursorBlink = !info.interactive_lock;
    }
  }, [theme, mode, info.interactive_lock]);

  // One WebSocket per attempt; a reconnect starts from a clean screen and gets the replay.
  useEffect(() => {
    const x = term.current;
    if (!x) return;
    if (attempt > 0) x.reset();
    changeState("connecting");
    const sock = new WebSocket(terminals.wsUrl(termId));
    sock.binaryType = "arraybuffer";
    ws.current = sock;
    let exited = false;
    const ping = window.setInterval(() => {
      if (sock.readyState === WebSocket.OPEN) sock.send(JSON.stringify({ type: "ping" }));
    }, 25_000);
    sock.onopen = () => {
      changeState("open");
      try {
        fit.current?.fit();
      } catch {
        /* not laid out yet */
      }
      sendResize();
    };
    sock.onmessage = (ev) => {
      if (typeof ev.data === "string") {
        let msg: { type?: string; code?: number | null; interactive_lock?: boolean };
        try {
          msg = JSON.parse(ev.data);
        } catch {
          return;
        }
        if (msg.type === "exit") {
          exited = true;
          setExitCode(msg.code ?? null);
          changeState("exited", msg.code ?? null);
        } else if (msg.type === "lock" && typeof msg.interactive_lock === "boolean") {
          lockedRef.current = msg.interactive_lock;
          report.current.onLockChange?.(termId, msg.interactive_lock);
        }
        return;
      }
      x.write(new Uint8Array(ev.data as ArrayBuffer));
    };
    sock.onclose = () => {
      if (!exited) changeState("closed");
    };
    return () => {
      window.clearInterval(ping);
      sock.onclose = null;
      sock.close();
      if (ws.current === sock) ws.current = null;
    };
  }, [termId, attempt, changeState, sendResize]);

  // Refit, focus, and attach hardware WebGL2 renderer while this tab is visible.
  // Releasing WebGL when hidden keeps total active contexts at 1 even with many tabs.
  useEffect(() => {
    if (!active) return;
    const x = term.current;
    let webgl: WebglAddon | null = null;
    if (x && hasHardwareWebGL2()) {
      try {
        const addon = new WebglAddon();
        addon.onContextLoss(() => {
          addon.dispose();
          if (webgl === addon) webgl = null;
        });
        x.loadAddon(addon);
        webgl = addon;
      } catch {
        // Fall back to xterm's built-in DOM renderer.
      }
    }
    const id = window.requestAnimationFrame(() => {
      try {
        fit.current?.fit();
      } catch {
        return;
      }
      sendResize();
      if (!lockedRef.current) term.current?.focus();
    });
    return () => {
      window.cancelAnimationFrame(id);
      if (webgl) {
        try {
          webgl.dispose();
        } catch {
          /* already disposed */
        }
        webgl = null;
      }
    };
  }, [active, sendResize]);

  return (
    <div className={`term-pane ${active ? "active" : ""}`} role="tabpanel" aria-hidden={!active}>
      <div className="term-meta">
        <span className="term-meta-left">
          {info.command ? `$ ${info.command}` : `${info.program} · ${info.cwd}`}
        </span>
        <span className="term-meta-right">
          {size.cols}×{size.rows}
        </span>
      </div>
      <div ref={host} className="term-host" />
      {state !== "open" && (
        <div className={`term-overlay ${state}`} role="status">
          <span>
            {state === "connecting"
              ? t("term.connecting")
              : state === "closed"
                ? t("term.disconnected")
                : info.aborted_by_user
                  ? t("term.aborted")
                  : exitCode != null
                    ? t("term.exited", { code: exitCode })
                    : t("term.exitedUnknown")}
          </span>
          {state === "closed" && (
            <button type="button" className="term-btn" onClick={() => setAttempt((n) => n + 1)}>
              {t("term.reconnect")}
            </button>
          )}
        </div>
      )}
    </div>
  );
});
