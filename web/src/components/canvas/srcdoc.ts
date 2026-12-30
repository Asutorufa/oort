/**
 * Builds the strict-sandboxed `srcdoc` HTML document for Canvas iframes
 * (`<iframe sandbox="allow-scripts" srcdoc={...} />`, NEVER `allow-same-origin`).
 *
 * Injects:
 * - `data-mode="light|dark"` and CSS custom properties (`--bg`, `--surface`, `--text`,
 *   `--text-muted`, `--border`, `--accent`)
 * - Bidirectional `window.oort` bridge (`ask`, `saveState`, `loadState`) over `postMessage`
 * - Console & runtime error capture (`console.log/info/warn/error`, `onerror`, `unhandledrejection`)
 * - Chrome DevTools-style Point-to-Edit element picker overlay
 */
import type { CanvasKind } from "./model";

export interface CanvasThemeTokens {
  bg: string;
  surface: string;
  text: string;
  textSecondary?: string;
  textMuted: string;
  border: string;
  accent: string;
  ok?: string;
  warn?: string;
  danger?: string;
}

/** Returns pre-escaped HTML (`<span class="hljs-...">...</span>`) or `null` to fall back to plain escaped text. */
export type CodeHighlighter = (code: string, language: string) => string | null;

/** Returns pre-rendered SVG markup for a fenced `mermaid` block in Markdown, or `null` to fall back to code. */
export type MermaidBlockRenderer = (code: string, index: number) => string | null;

export interface BuildSrcdocOptions {
  kind: CanvasKind;
  content: string;
  mode: "light" | "dark";
  tokens: CanvasThemeTokens;
  initialState?: unknown;
  /** Pre-rendered SVG markup when `kind === "mermaid"`. */
  mermaidSvg?: string | null;
  /** Optional Mermaid syntax error when `kind === "mermaid"`. */
  mermaidError?: string | null;
  /** Optional syntax highlighter for Markdown fenced code blocks. */
  highlightCode?: CodeHighlighter | null;
  /** Optional pre-rendered SVG lookup for fenced `mermaid` blocks inside Markdown. */
  renderMermaidBlock?: MermaidBlockRenderer | null;
  /** When true (inline micro-widgets), report intrinsic content height via `oort:canvas:resize`. */
  autoResize?: boolean;
}

function escapeHtml(s: string): string {
  return s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

/** Safe JSON serialization for embedding inside `<script>` tags. */
function safeInlineJson(value: unknown): string {
  return JSON.stringify(value ?? null)
    .replace(/</g, "\\u003c")
    .replace(/>/g, "\\u003e")
    .replace(/&/g, "\\u0026")
    .replace(/\u2028/g, "\\u2028")
    .replace(/\u2029/g, "\\u2029");
}

function themeCssBlock(tokens: CanvasThemeTokens, mode: "light" | "dark"): string {
  const dark = mode === "dark";
  const textSecondary = tokens.textSecondary || (dark ? "#B4B4BC" : "#52525B");
  const ok = tokens.ok || (dark ? "#6FCF97" : "#1F7A4C");
  const warn = tokens.warn || (dark ? "#F2C94C" : "#B45309");
  const danger = tokens.danger || (dark ? "#F87171" : "#DC2626");
  return `<style id="oort-canvas-theme">
:root {
  --bg: ${tokens.bg};
  --surface: ${tokens.surface};
  --text: ${tokens.text};
  --text-secondary: ${textSecondary};
  --text-muted: ${tokens.textMuted};
  --border: ${tokens.border};
  --accent: ${tokens.accent};
  --ok: ${ok};
  --warn: ${warn};
  --danger: ${danger};
}
</style>`;
}

/**
 * Injected bridge script:
 * 1. `window.oort` SDK (`ask`, `saveState`, `loadState`)
 * 2. Console & uncaught error forwarding
 * 3. Live theme token updates (`oort:canvas:theme`)
 * 4. Point-to-Edit hover highlight & click selection (`oort:canvas:pick-mode`)
 */
function bridgeScript(initialState: unknown, autoResize = false): string {
  const resizeSnippet = autoResize
    ? `
  var _lastH = 0;
  var _rafId = 0;
  function measureHeight() {
    var b = document.body;
    if (!b) return 0;
    var cs = window.getComputedStyle ? window.getComputedStyle(b) : null;
    var padBottom = cs ? (parseFloat(cs.paddingBottom) || 0) : 0;
    var padTop = cs ? (parseFloat(cs.paddingTop) || 0) : 0;
    var borderBottom = cs ? (parseFloat(cs.borderBottomWidth) || 0) : 0;
    var borderTop = cs ? (parseFloat(cs.borderTopWidth) || 0) : 0;
    var marginTop = cs ? (parseFloat(cs.marginTop) || 0) : 0;
    var marginBottom = cs ? (parseFloat(cs.marginBottom) || 0) : 0;
    var bodyH = b.getBoundingClientRect().height + marginTop + marginBottom;
    var minTop = Infinity;
    var maxBottom = 0;
    var scrollY = window.scrollY || window.pageYOffset || 0;
    for (var i = 0; i < b.children.length; i++) {
      var ch = b.children[i];
      if (!ch || (ch.getAttribute && ch.getAttribute("data-oort-overlay") === "1")) continue;
      if (ch.tagName === "SCRIPT" || ch.tagName === "STYLE" || ch.tagName === "LINK" || ch.tagName === "META" || ch.tagName === "NOSCRIPT" || ch.tagName === "TEMPLATE") continue;
      var r = ch.getBoundingClientRect();
      if (r.height > 0 || r.width > 0) {
        var ccs = window.getComputedStyle ? window.getComputedStyle(ch) : null;
        var cmt = ccs ? Math.max(0, parseFloat(ccs.marginTop) || 0) : 0;
        var cmb = ccs ? Math.max(0, parseFloat(ccs.marginBottom) || 0) : 0;
        var top = r.top + scrollY - cmt;
        var bottom = r.bottom + scrollY + cmb;
        if (top < minTop) minTop = top;
        if (bottom > maxBottom) maxBottom = bottom;
      }
    }
    var h = bodyH;
    if (minTop < Infinity && maxBottom > minTop) {
      var spanH = (maxBottom - minTop) + padTop + padBottom + borderTop + borderBottom;
      if (spanH > h) h = spanH;
    }
    return Math.ceil(h);
  }
  function reportHeight() {
    if (_rafId) return;
    var run = function() {
      _rafId = 0;
      var h = measureHeight();
      if (h > 0 && h !== _lastH) {
        _lastH = h;
        post({ type: "oort:canvas:resize", height: h });
      }
    };
    if (typeof requestAnimationFrame === "function") {
      _rafId = requestAnimationFrame(run);
    } else {
      run();
    }
  }
  function startObserve() {
    reportHeight();
    if (typeof ResizeObserver !== "undefined" && document.body) {
      try {
        var ro = new ResizeObserver(reportHeight);
        ro.observe(document.body);
      } catch (_) {}
    }
    if (typeof MutationObserver !== "undefined" && document.body) {
      try {
        var mo = new MutationObserver(reportHeight);
        mo.observe(document.body, { childList: true, subtree: true, attributes: true, characterData: true });
      } catch (_) {}
    }
  }
  if (document.readyState === "loading") {
    window.addEventListener("DOMContentLoaded", startObserve);
  } else {
    startObserve();
  }
  window.addEventListener("load", reportHeight);
  setTimeout(reportHeight, 60);
  setTimeout(reportHeight, 250);
  setTimeout(reportHeight, 600);
`
    : "";
  return `<script id="oort-canvas-bridge">
(function() {
  var _state = ${safeInlineJson(initialState)};
  function post(msg) {
    try { window.parent.postMessage(msg, "*"); } catch (_) {}
  }

  window.oort = {
    ask: function(prompt) {
      if (typeof prompt === "string" && prompt.trim()) {
        post({ type: "oort:canvas:ask", prompt: prompt });
      }
    },
    saveState: function(data) {
      _state = data;
      post({ type: "oort:canvas:save-state", data: data });
    },
    loadState: function() {
      return _state;
    }
  };

  function formatArg(a) {
    if (typeof a === "string") return a;
    if (a instanceof Error) return a.stack || a.message || String(a);
    try { return JSON.stringify(a); } catch (_) { return String(a); }
  }
  ["log", "info", "warn", "error"].forEach(function(level) {
    var orig = console[level];
    console[level] = function() {
      var parts = [];
      for (var i = 0; i < arguments.length; i++) parts.push(formatArg(arguments[i]));
      post({ type: "oort:canvas:console", level: level, message: parts.join(" ") });
      if (typeof orig === "function") return orig.apply(console, arguments);
    };
  });
  window.addEventListener("error", function(e) {
    var loc = e.lineno ? " (line " + e.lineno + ")" : "";
    post({ type: "oort:canvas:console", level: "error", message: (e.message || "Script error") + loc });
  });
  window.addEventListener("unhandledrejection", function(e) {
    var r = e.reason;
    var msg = r instanceof Error ? (r.message || String(r)) : formatArg(r);
    post({ type: "oort:canvas:console", level: "error", message: "Unhandled promise rejection: " + msg });
  });

  // Point-to-Edit inspector overlay (mouse hover + touch tap vs. scroll distinction)
  var pickEnabled = false;
  var overlay = null;
  var badge = null;
  var lockedEl = null;
  var touchStartX = 0;
  var touchStartY = 0;
  var touchTracking = false;
  var touchMoved = false;
  var lastTouchPickTs = 0;
  var TOUCH_DRAG_THRESHOLD = 10;

  function ensureOverlay() {
    if (overlay) return;
    overlay = document.createElement("div");
    overlay.setAttribute("data-oort-overlay", "1");
    overlay.style.cssText = "position:fixed;pointer-events:none;z-index:2147483646;border:2px solid var(--accent,#2F6B52);background:rgba(47,107,82,0.12);border-radius:4px;transition:all 60ms ease;display:none;";
    badge = document.createElement("div");
    badge.setAttribute("data-oort-overlay", "1");
    badge.style.cssText = "position:fixed;pointer-events:none;z-index:2147483647;background:var(--accent,#2F6B52);color:#fff;font:600 11px/1.3 ui-monospace,SFMono-Regular,Menlo,monospace;padding:2px 6px;border-radius:4px;white-space:nowrap;max-width:260px;overflow:hidden;text-overflow:ellipsis;display:none;";
    document.documentElement.appendChild(overlay);
    document.documentElement.appendChild(badge);
  }

  function hideOverlay() {
    if (overlay) overlay.style.display = "none";
    if (badge) badge.style.display = "none";
  }

  function showOverlayFor(el) {
    if (isOverlayEl(el)) { hideOverlay(); return; }
    ensureOverlay();
    var r = el.getBoundingClientRect();
    overlay.style.display = "block";
    overlay.style.left = r.left + "px";
    overlay.style.top = r.top + "px";
    overlay.style.width = r.width + "px";
    overlay.style.height = r.height + "px";
    badge.textContent = buildSelector(el);
    badge.style.display = "block";
    badge.style.left = Math.max(4, Math.min(window.innerWidth - 180, r.left)) + "px";
    badge.style.top = (r.top > 24 ? r.top - 22 : r.bottom + 4) + "px";
  }

  function buildSelector(el) {
    if (!el || !el.tagName) return "element";
    var sel = el.tagName.toLowerCase();
    if (el.id) sel += "#" + el.id;
    var cls = typeof el.className === "string" ? el.className : (el.className && el.className.baseVal) || "";
    var classes = cls.trim().split(/\\s+/).filter(Boolean).slice(0, 3);
    if (classes.length) sel += "." + classes.join(".");
    return sel;
  }

  function isOverlayEl(el) {
    return !el || (el.getAttribute && el.getAttribute("data-oort-overlay") === "1") || el === document.documentElement || el === document.body;
  }

  function selectElement(el) {
    lockedEl = el;
    showOverlayFor(el);
    var r = el.getBoundingClientRect();
    var snippet = (el.outerHTML || "").replace(/\\s+/g, " ").trim().slice(0, 180);
    post({
      type: "oort:canvas:picked",
      selector: buildSelector(el),
      snippet: snippet,
      rect: { top: r.top, left: r.left, width: r.width, height: r.height }
    });
  }

  document.addEventListener("pointerdown", function() {
    post({ type: "oort:canvas:interact" });
  }, { capture: true, passive: true });

  document.addEventListener("mousemove", function(e) {
    if (!pickEnabled || lockedEl) return;
    var el = document.elementFromPoint(e.clientX, e.clientY);
    showOverlayFor(el);
  }, true);

  document.addEventListener("mouseleave", function() {
    if (pickEnabled && !lockedEl) hideOverlay();
  }, true);

  document.addEventListener("touchstart", function(e) {
    if (!pickEnabled) return;
    if (!e.touches || e.touches.length !== 1) {
      touchTracking = false;
      touchMoved = true;
      return;
    }
    touchTracking = true;
    touchMoved = false;
    touchStartX = e.touches[0].clientX;
    touchStartY = e.touches[0].clientY;
  }, { capture: true, passive: true });

  document.addEventListener("touchmove", function(e) {
    if (!pickEnabled || !touchTracking) return;
    if (!e.touches || e.touches.length !== 1) {
      touchMoved = true;
      return;
    }
    var dx = e.touches[0].clientX - touchStartX;
    var dy = e.touches[0].clientY - touchStartY;
    if (dx * dx + dy * dy > TOUCH_DRAG_THRESHOLD * TOUCH_DRAG_THRESHOLD) {
      touchMoved = true;
    }
  }, { capture: true, passive: true });

  document.addEventListener("touchcancel", function() {
    touchTracking = false;
    touchMoved = false;
  }, { capture: true, passive: true });

  document.addEventListener("touchend", function(e) {
    if (!pickEnabled || !touchTracking) return;
    var wasDrag = touchMoved;
    touchTracking = false;
    touchMoved = false;
    if (wasDrag) return;
    var t = e.changedTouches && e.changedTouches[0];
    if (!t) return;
    var el = document.elementFromPoint(t.clientX, t.clientY);
    if (isOverlayEl(el)) return;
    e.preventDefault();
    e.stopPropagation();
    lastTouchPickTs = Date.now();
    selectElement(el);
  }, { capture: true, passive: false });

  document.addEventListener("click", function(e) {
    if (!pickEnabled) return;
    if (Date.now() - lastTouchPickTs < 450) {
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    var el = document.elementFromPoint(e.clientX, e.clientY);
    if (isOverlayEl(el)) return;
    e.preventDefault();
    e.stopPropagation();
    selectElement(el);
  }, true);

  function refreshLockedOverlay() {
    if (pickEnabled && lockedEl && document.contains(lockedEl)) {
      showOverlayFor(lockedEl);
    }
  }
  window.addEventListener("scroll", refreshLockedOverlay, { capture: true, passive: true });
  window.addEventListener("resize", refreshLockedOverlay, { passive: true });

  window.addEventListener("message", function(e) {
    var d = e.data;
    if (!d || typeof d !== "object") return;
    if (d.type === "oort:canvas:pick-mode") {
      pickEnabled = !!d.enabled;
      document.documentElement.style.cursor = pickEnabled ? "crosshair" : "";
      if (!pickEnabled) {
        lockedEl = null;
        hideOverlay();
      }
    } else if (d.type === "oort:canvas:clear-pick") {
      lockedEl = null;
      hideOverlay();
    } else if (d.type === "oort:canvas:theme" && d.tokens) {
      document.documentElement.setAttribute("data-mode", d.mode === "dark" ? "dark" : "light");
      var root = document.documentElement.style;
      root.setProperty("--bg", d.tokens.bg);
      root.setProperty("--surface", d.tokens.surface);
      root.setProperty("--text", d.tokens.text);
      if (d.tokens.textSecondary) root.setProperty("--text-secondary", d.tokens.textSecondary);
      root.setProperty("--text-muted", d.tokens.textMuted);
      root.setProperty("--border", d.tokens.border);
      root.setProperty("--accent", d.tokens.accent);
      if (d.tokens.ok) root.setProperty("--ok", d.tokens.ok);
      if (d.tokens.warn) root.setProperty("--warn", d.tokens.warn);
      if (d.tokens.danger) root.setProperty("--danger", d.tokens.danger);
    }
  });${resizeSnippet}
})();
</script>`;
}

function renderCodeBlock(rawCode: string, codeLang: string, highlightCode?: CodeHighlighter | null): string {
  const lang = codeLang.trim().toLowerCase();
  const highlighted = lang && highlightCode ? highlightCode(rawCode, lang) : null;
  const body = highlighted ?? escapeHtml(rawCode);
  const cls = lang ? ` class="hljs language-${escapeHtml(lang)}"` : "";
  const label = lang ? `<div class="code-lang">${escapeHtml(lang)}</div>` : "";
  return `<div class="md-code">${label}<pre><code${cls}>${body}</code></pre></div>`;
}

interface OpenFence {
  char: "`" | "~";
  len: number;
  indent: number;
  lang: string;
}

function parseOpeningFence(line: string): OpenFence | null {
  const m = /^([ \t]*)(`{3,}|~{3,})(.*)$/.exec(line);
  if (!m) return null;
  const char = m[2][0] as "`" | "~";
  const info = m[3];
  if (char === "`" && info.includes("`")) return null;
  const lang = info.trim().split(/\s+/)[0]?.toLowerCase() ?? "";
  return { char, len: m[2].length, indent: m[1].replace(/\t/g, "    ").length, lang };
}

function stripFenceIndent(line: string, indent: number): string {
  let i = 0;
  while (i < line.length && i < indent && line[i] === " ") i += 1;
  return line.slice(i);
}

function isClosingFence(line: string, open: OpenFence): boolean {
  const rest = stripFenceIndent(line, open.indent);
  const re = open.char === "`" ? /^[ ]{0,3}(`{3,})[ \t]*$/ : /^[ ]{0,3}(~{3,})[ \t]*$/;
  const m = re.exec(rest);
  return m !== null && m[1].length >= open.len;
}

/** Extracts fenced `mermaid` code blocks from Markdown in document order. */
export function extractMarkdownMermaidBlocks(src: string): string[] {
  const lines = src.replace(/\r\n?/g, "\n").split("\n");
  const blocks: string[] = [];
  let open: OpenFence | null = null;
  let codeBuf: string[] = [];

  for (const line of lines) {
    if (open) {
      if (isClosingFence(line, open)) {
        if (open.lang === "mermaid") blocks.push(codeBuf.join("\n"));
        open = null;
        codeBuf = [];
      } else {
        codeBuf.push(stripFenceIndent(line, open.indent));
      }
      continue;
    }
    const fence = parseOpeningFence(line);
    if (fence) {
      open = fence;
      codeBuf = [];
    }
  }
  if (open && open.lang === "mermaid") {
    blocks.push(codeBuf.join("\n"));
  }
  return blocks;
}

/** Lightweight, zero-dependency Markdown-to-HTML renderer for Canvas `markdown` artifacts. */
export function renderMarkdownToHtml(
  src: string,
  highlightCode?: CodeHighlighter | null,
  renderMermaidBlock?: MermaidBlockRenderer | null,
): string {
  const lines = src.replace(/\r\n?/g, "\n").split("\n");
  const out: string[] = [];
  let openFence: OpenFence | null = null;
  let codeBuf: string[] = [];
  let mermaidIndex = 0;
  let inUl = false;
  let inOl = false;
  let inQuote = false;
  let tableRows: string[][] | null = null;

  const flushCode = () => {
    const raw = codeBuf.join("\n");
    const lang = openFence?.lang ?? "";
    if (lang === "mermaid") {
      const svg = renderMermaidBlock ? renderMermaidBlock(raw, mermaidIndex) : null;
      mermaidIndex += 1;
      if (svg) {
        out.push(`<div class="md-mermaid">${svg}</div>`);
        return;
      }
    }
    out.push(renderCodeBlock(raw, lang, highlightCode));
  };

  const closeLists = () => {
    if (inUl) {
      out.push("</ul>");
      inUl = false;
    }
    if (inOl) {
      out.push("</ol>");
      inOl = false;
    }
    if (inQuote) {
      out.push("</blockquote>");
      inQuote = false;
    }
    if (tableRows) {
      const [head, ...body] = tableRows;
      let html = '<div class="md-table-wrap"><table><thead><tr>';
      for (const cell of head) html += `<th>${inlineMd(cell)}</th>`;
      html += "</tr></thead>";
      if (body.length) {
        html += "<tbody>";
        for (const row of body) {
          html += "<tr>";
          for (const cell of row) html += `<td>${inlineMd(cell)}</td>`;
          html += "</tr>";
        }
        html += "</tbody>";
      }
      html += "</table></div>";
      out.push(html);
      tableRows = null;
    }
  };

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const trimmed = line.trim();

    if (openFence) {
      if (isClosingFence(line, openFence)) {
        flushCode();
        openFence = null;
        codeBuf = [];
      } else {
        codeBuf.push(stripFenceIndent(line, openFence.indent));
      }
      continue;
    }

    const fence = parseOpeningFence(line);
    if (fence) {
      closeLists();
      openFence = fence;
      codeBuf = [];
      continue;
    }

    if (!trimmed) {
      closeLists();
      continue;
    }

    if (/^[-*_]{3,}$/.test(trimmed)) {
      closeLists();
      out.push("<hr />");
      continue;
    }

    const heading = /^(#{1,6})\s+(.+)$/.exec(trimmed);
    if (heading) {
      closeLists();
      const lvl = heading[1].length;
      out.push(`<h${lvl}>${inlineMd(heading[2])}</h${lvl}>`);
      continue;
    }

    // Markdown table detection
    if (trimmed.includes("|")) {
      const next = lines[i + 1]?.trim() ?? "";
      const isSep = /^\|?[\s:-]+\|[\s|:-]*$/.test(next);
      if (!tableRows && isSep) {
        closeLists();
        tableRows = [splitTableRow(trimmed)];
        i += 1; // skip separator row
        continue;
      }
      if (tableRows) {
        tableRows.push(splitTableRow(trimmed));
        continue;
      }
    } else if (tableRows) {
      closeLists();
    }

    const quote = /^>\s?(.*)$/.exec(trimmed);
    if (quote) {
      if (inUl) {
        out.push("</ul>");
        inUl = false;
      }
      if (inOl) {
        out.push("</ol>");
        inOl = false;
      }
      if (!inQuote) {
        out.push("<blockquote>");
        inQuote = true;
      }
      out.push(`<p>${inlineMd(quote[1])}</p>`);
      continue;
    }

    const ul = /^[-*+]\s+(.+)$/.exec(trimmed);
    if (ul) {
      if (inOl) {
        out.push("</ol>");
        inOl = false;
      }
      if (inQuote) {
        out.push("</blockquote>");
        inQuote = false;
      }
      if (!inUl) {
        out.push("<ul>");
        inUl = true;
      }
      out.push(`<li>${inlineMd(ul[1])}</li>`);
      continue;
    }

    const ol = /^\d+\.\s+(.+)$/.exec(trimmed);
    if (ol) {
      if (inUl) {
        out.push("</ul>");
        inUl = false;
      }
      if (inQuote) {
        out.push("</blockquote>");
        inQuote = false;
      }
      if (!inOl) {
        out.push("<ol>");
        inOl = true;
      }
      out.push(`<li>${inlineMd(ol[1])}</li>`);
      continue;
    }

    closeLists();
    out.push(`<p>${inlineMd(trimmed)}</p>`);
  }

  if (openFence) {
    flushCode();
  }
  closeLists();
  return out.join("\n");
}

function splitTableRow(line: string): string[] {
  return line
    .replace(/^\|/, "")
    .replace(/\|$/, "")
    .split("|")
    .map((c) => c.trim());
}

function inlineMd(raw: string): string {
  let s = escapeHtml(raw);
  s = s.replace(/`([^`]+)`/g, "<code>$1</code>");
  s = s.replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>");
  s = s.replace(/\*([^*]+)\*/g, "<em>$1</em>");
  s = s.replace(/~~([^~]+)~~/g, "<del>$1</del>");
  s = s.replace(/\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)/g, '<a href="$2" target="_blank" rel="noreferrer noopener">$1</a>');
  return s;
}

const SHELL_BASE_CSS = `
* { box-sizing: border-box; }
html, body {
  margin: 0;
  padding: 0;
  background: var(--bg);
  color: var(--text);
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Inter, system-ui, sans-serif;
  line-height: 1.6;
  -webkit-font-smoothing: antialiased;
}
`;

export function buildCanvasSrcdoc(opts: BuildSrcdocOptions): string {
  const { kind, content, mode, tokens, initialState, mermaidSvg, mermaidError, highlightCode, renderMermaidBlock, autoResize } = opts;
  const injected = `${themeCssBlock(tokens, mode)}\n${bridgeScript(initialState, !!autoResize)}`;

  if (kind === "html") {
    const trimmed = content.trim();
    const hasHtmlTag = /<html[\s>]/i.test(trimmed);
    if (hasHtmlTag) {
      let doc = trimmed.replace(/<html([^>]*)>/i, (_m, attrs: string) => {
        if (/data-mode=/i.test(attrs)) return `<html${attrs}>`;
        return `<html${attrs} data-mode="${mode}">`;
      });
      const autoResizeReset = autoResize
        ? `\n<style id="oort-autoresize-reset">html, body { height: auto !important; min-height: 0 !important; }</style>`
        : "";
      if (/<head[\s>]/i.test(doc)) {
        doc = doc.replace(/<head([^>]*)>/i, `<head$1>\n${injected}`);
        if (autoResizeReset && /<\/head>/i.test(doc)) {
          doc = doc.replace(/<\/head>/i, `${autoResizeReset}\n</head>`);
        } else if (autoResizeReset) {
          doc = doc.replace(/<head([^>]*)>/i, `<head$1>${autoResizeReset}`);
        }
      } else {
        doc = doc.replace(/<html([^>]*)>/i, `<html$1><head>${injected}${autoResizeReset}</head>`);
      }
      return doc;
    }
    return `<!doctype html>
<html data-mode="${mode}">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
${injected}
<style>${SHELL_BASE_CSS} ${autoResize ? "html, body { height: auto; min-height: 0; } body { padding: 12px; }" : "html, body { height: 100%; } body { padding: 20px; }"}</style>
</head>
<body>${content}</body>
</html>`;
  }

  if (kind === "svg") {
    return `<!doctype html>
<html data-mode="${mode}">
<head>
<meta charset="utf-8" />
${injected}
<style>
${SHELL_BASE_CSS}
body { ${autoResize ? "" : "min-height: 100vh; "}display: flex; align-items: center; justify-content: center; padding: ${autoResize ? "16px" : "24px"}; }
svg { display: block; max-width: 100%; height: auto; }
</style>
</head>
<body>${content}</body>
</html>`;
  }

  if (kind === "mermaid") {
    const body = mermaidSvg
      ? `<div class="mermaid-wrap">${mermaidSvg}</div>`
      : mermaidError
        ? `<div class="err"><strong>Mermaid error</strong><pre>${escapeHtml(mermaidError)}</pre></div>`
        : `<div class="loading">Rendering diagram…</div>`;
    return `<!doctype html>
<html data-mode="${mode}">
<head>
<meta charset="utf-8" />
${injected}
<style>
${SHELL_BASE_CSS}
body { min-height: 100vh; display: flex; align-items: center; justify-content: center; padding: 24px; }
.mermaid-wrap { width: 100%; display: flex; justify-content: center; }
.mermaid-wrap svg { max-width: 100%; height: auto; }
.loading { color: var(--text-muted); font-size: 13px; }
.err { max-width: 640px; padding: 14px 16px; border: 1px solid var(--border); border-radius: 10px; background: var(--surface); }
.err pre { white-space: pre-wrap; font-size: 12px; color: var(--text-muted); margin: 8px 0 0; }
</style>
</head>
<body>${body}</body>
</html>`;
  }

  // markdown
  const rendered = renderMarkdownToHtml(content, highlightCode, renderMermaidBlock);
  return `<!doctype html>
<html data-mode="${mode}">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
${injected}
<style>
${SHELL_BASE_CSS}
body { padding: 28px 32px; }
article { max-width: 740px; margin: 0 auto; font-size: 14.5px; }
h1, h2, h3, h4 { line-height: 1.3; margin: 1.4em 0 0.5em; font-weight: 650; }
h1 { font-size: 1.75em; margin-top: 0; padding-bottom: 0.3em; border-bottom: 1px solid var(--border); }
h2 { font-size: 1.35em; }
h3 { font-size: 1.12em; }
p { margin: 0.75em 0; }
a { color: var(--accent); text-decoration: none; }
a:hover { text-decoration: underline; }
code { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 0.88em; background: var(--surface); padding: 2px 5px; border-radius: 5px; border: 1px solid var(--border); }
.md-code { position: relative; margin: 1em 0; background: var(--surface); border: 1px solid var(--border); border-radius: 10px; overflow: hidden; }
.md-code .code-lang { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 11px; color: var(--text-muted); padding: 6px 14px 0; text-transform: lowercase; }
.md-code pre { margin: 0; background: transparent; border: 0; border-radius: 0; padding: 10px 14px 12px; overflow-x: auto; }
.md-mermaid { margin: 1em 0; padding: 14px; background: var(--surface); border: 1px solid var(--border); border-radius: 10px; display: flex; justify-content: center; overflow-x: auto; }
.md-mermaid svg { max-width: 100%; height: auto; display: block; }
pre { background: var(--surface); border: 1px solid var(--border); border-radius: 10px; padding: 12px 14px; overflow-x: auto; }
pre code { background: none; border: 0; padding: 0; font-size: 12.5px; line-height: 1.55; }
.hljs-comment, .hljs-quote { color: var(--text-muted); font-style: italic; }
.hljs-keyword, .hljs-selector-tag, .hljs-built_in, .hljs-type { color: var(--text); font-weight: 600; }
.hljs-string, .hljs-regexp, .hljs-addition, .hljs-attribute { color: var(--ok); }
.hljs-number, .hljs-literal, .hljs-symbol { color: var(--warn); }
.hljs-title, .hljs-section, .hljs-function .hljs-title { color: var(--accent); }
.hljs-attr, .hljs-variable, .hljs-template-variable, .hljs-property { color: var(--text-secondary); }
.hljs-meta, .hljs-deletion { color: var(--danger); }
blockquote { margin: 1em 0; padding: 4px 14px; border-left: 3px solid var(--accent); color: var(--text-muted); }
ul, ol { padding-left: 1.5em; margin: 0.6em 0; }
li { margin: 0.25em 0; }
hr { border: 0; border-top: 1px solid var(--border); margin: 1.5em 0; }
.md-table-wrap { overflow-x: auto; margin: 1em 0; }
table { width: 100%; border-collapse: collapse; font-size: 13.5px; }
th, td { border: 1px solid var(--border); padding: 7px 10px; text-align: left; }
th { background: var(--surface); font-weight: 600; }
</style>
</head>
<body><article>${rendered}</article></body>
</html>`;
}
