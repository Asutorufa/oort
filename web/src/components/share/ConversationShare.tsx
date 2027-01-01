import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { errorText, sessions } from "../../api";
import { share, type ConversationSnapshot, type ShareOptions, type ShareSource, type ShareTable, type ShareTools, type ShareTurn } from "../../api/share";
import { CopyIcon, DownloadIcon, Spinner } from "../../brand/Icons";
import { useT } from "../../i18n";
import { isPrivateSession } from "../../lib/privateChat";
import { captureSharedPage, svgBase64Url, type Picture } from "../../lib/share/capture";
import { drawDiagram } from "../../lib/share/diagram";
import { saveText } from "../../lib/share/save";
import { chosenTurns, diagramsIn, fileStem, turnLine, widgetsIn, type WidgetBlock } from "../../lib/share/sources";
import { currentLook, useTheme, type Mode } from "../../theme/ThemeProvider";
import { Modal } from "../common";
import { Checkbox, SegmentedControl } from "../ui";
import { LinkMaker } from "./LinkMaker";
import { useShareActions } from "./useShareActions";
import { WidgetStage, type DrawnWidget, type Stage } from "./WidgetStage";

/** Width of the page in a picture: the column of the chat. */
const PNG_WIDTH = 760;

type Conversation = Extract<ShareSource, { type: "conversation" }>;
/** What the preview shows, and everything made from it is made of. */
interface Page {
  source: Conversation;
  html: string;
}

export function ConversationShare({ sessionId, title, onClose }: { sessionId: string; title: string; onClose: () => void }) {
  const t = useT();
  const { mode, theme } = useTheme();
  const [turns, setTurns] = useState<ShareTurn[] | null>(null);
  const [chosen, setChosen] = useState<ReadonlySet<number>>(new Set());
  const [opts, setOpts] = useState<Omit<ShareOptions, "turns">>({
    include_thinking: false,
    tools: "hide",
    redact_paths: true,
    look: currentLook(mode, theme),
    show_model: true,
    show_header: true,
    show_footer: true,
  });
  const set = <K extends keyof typeof opts>(k: K, v: (typeof opts)[K]) => setOpts((o) => ({ ...o, [k]: v }));
  const [page, setPage] = useState<Page | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [stage, setStage] = useState<Stage | null>(null);
  const { busy, run, copyPng, savePng } = useShareActions();

  // The list to choose from: every turn, whatever the page will show of it.
  useEffect(() => {
    const c = new AbortController();
    share
      .conversation({ type: "conversation", session_id: sessionId, options: { turns: null, include_thinking: true, tools: "summary", redact_paths: true, look: currentLook("light"), show_model: false, show_header: true, show_footer: false } }, c.signal)
      .then((s) => {
        setTurns(s.turns);
        setChosen(new Set(s.turns.map((x) => x.seq)));
      })
      .catch((e) => !c.signal.aborted && setError(errorText(e)));
    return () => c.abort();
  }, [sessionId]);

  const picked = useMemo(() => turns && chosenTurns(turns.map((x) => x.seq), chosen), [turns, chosen]);
  const none = turns !== null && chosen.size === 0;

  // Drawings are kept: most changes to the options leave them as they are.
  const drawn = useRef(new Map<string, string>());
  const drawnWidgets = useRef(new Map<string, DrawnWidget | null>());
  const drawWidgets = useCallback((widgets: WidgetBlock[], mode: Mode) => new Promise<Record<string, DrawnWidget>>((done) => setStage({ widgets, mode, done })), []);
  const pictures = useCallback(
    async (s: ConversationSnapshot) => {
      const known = drawn.current;
      const diagrams: Record<string, string> = {};
      for (const source of diagramsIn(s.turns)) {
        const key = `d:${s.look.mode}:${source}`;
        if (!known.has(key)) {
          const svg = await drawDiagram(source, s.look.mode, theme);
          known.set(key, svg ? svgBase64Url(svg) : "");
        }
        // Empty for one with a mistake: the server need not try it again.
        diagrams[source] = known.get(key) ?? "";
      }
      const all = widgetsIn(s.turns);
      const seen = drawnWidgets.current;
      // What a card says depends on the options too: paths may be hidden in it.
      const key = (w: WidgetBlock) => JSON.stringify([s.look.mode, w.call_id, w.title, w.spec]);
      const missing = all.filter((w) => !seen.has(key(w)));
      if (missing.length) {
        const made = await drawWidgets(missing, s.look.mode);
        setStage(null);
        for (const w of missing) seen.set(key(w), made[w.call_id] ?? null);
      }
      const widgets: Record<string, string> = {};
      const tables: Record<string, ShareTable> = {};
      for (const w of all) {
        const d = seen.get(key(w));
        if (d) widgets[w.call_id] = d.picture;
        if (d?.table) tables[w.call_id] = d.table;
      }
      return { diagrams, widgets, tables };
    },
    [drawWidgets, theme],
  );

  useEffect(() => {
    if (!turns || none) return;
    const c = new AbortController();
    setPage(null);
    setError(null);
    const timer = window.setTimeout(async () => {
      try {
        const source: Conversation = { type: "conversation", session_id: sessionId, options: { ...opts, turns: picked } };
        const snapshot = await share.conversation(source, c.signal);
        const full = { ...source, ...(await pictures(snapshot)) };
        if (c.signal.aborted) return;
        const html = await share.html(full);
        if (!c.signal.aborted) setPage({ source: full, html });
      } catch (e) {
        if (!c.signal.aborted) setError(errorText(e));
      }
    }, 250);
    return () => {
      window.clearTimeout(timer);
      c.abort();
      setStage(null);
    };
  }, [turns, none, picked, opts, sessionId, pictures]);

  const stem = fileStem(title, "conversation");
  const toggle = (seq: number) =>
    setChosen((s) => {
      const next = new Set(s);
      if (!next.delete(seq)) next.add(seq);
      return next;
    });

  // Copying asks for the picture right after downloading it more often than not.
  const last = useRef<{ page: Page; picture: Promise<Picture> } | null>(null);
  const picture = async ({ source, html }: Page) => {
    // Nobody can scroll a picture, so it has the tables drawn in full.
    const still = Object.keys(source.tables ?? {}).length ? await share.html({ ...source, tables: {} }) : html;
    return captureSharedPage(still, PNG_WIDTH);
  };
  const draw = () => {
    if (!page) return Promise.reject(new Error(t("share.previewing")));
    if (last.current?.page !== page) last.current = { page, picture: picture(page) };
    const made = last.current.picture;
    made.catch(() => (last.current = null));
    return made;
  };
  const ready = page !== null && busy === null && !none;

  return (
    <Modal title={t("share.title")} subtitle={t("share.subtitle")} size="lg" onClose={onClose}>
      <div className="share-grid">
        <div className="share-side">
          <div className="share-field">
            <div className="share-field-head">
              <span className="export-label">{t("share.turns")}</span>
              {turns && <span className="share-count">{t("share.turnsCount", { n: chosen.size, total: turns.length })}</span>}
              <span className="spacer" />
              <button type="button" className="text-btn" disabled={!turns} onClick={() => setChosen(new Set(turns?.map((x) => x.seq)))}>
                {t("share.all")}
              </button>
              <button type="button" className="text-btn" disabled={!turns} onClick={() => setChosen(new Set())}>
                {t("share.none")}
              </button>
            </div>
            <div className="share-turns" role="group" aria-label={t("share.turns")}>
              {turns?.map((x) => (
                <Checkbox
                  key={x.seq}
                  className="share-turn"
                  checked={chosen.has(x.seq)}
                  onChange={() => toggle(x.seq)}
                  label={
                    <span className="share-turn-text">
                      <b>{t(x.role === "user" ? "share.you" : "share.assistant")}</b> {turnLine(x) ?? t("share.noWords")}
                    </span>
                  }
                />
              ))}
              {!turns && !error && <Spinner size={14} />}
            </div>
          </div>
          <div className="share-field">
            <span className="export-label">{t("share.tools")}</span>
            <SegmentedControl<ShareTools>
              full
              size="sm"
              ariaLabel={t("share.tools")}
              value={opts.tools}
              onChange={(v) => set("tools", v)}
              options={[
                { value: "hide", label: t("share.tools.hide") },
                { value: "summary", label: t("share.tools.summary") },
                { value: "full", label: t("share.tools.full") },
              ]}
            />
            {opts.tools === "full" && <p className="backup-warn">{t("share.tools.fullWarn")}</p>}
          </div>
          <div className="share-field">
            <span className="export-label">{t("share.theme")}</span>
            <SegmentedControl<Mode>
              full
              size="sm"
              ariaLabel={t("share.theme")}
              value={opts.look.mode}
              onChange={(v) => set("look", currentLook(v, theme))}
              options={[
                { value: "light", label: t("share.theme.light") },
                { value: "dark", label: t("share.theme.dark") },
              ]}
            />
          </div>
          <div className="share-field">
            <span className="export-label">{t("share.include")}</span>
            <div className="share-checks">
              <Checkbox checked={opts.include_thinking} onChange={(v) => set("include_thinking", v)} label={t("share.thinking")} />
              <Checkbox checked={opts.show_header} onChange={(v) => set("show_header", v)} label={t("share.header")} />
              <Checkbox checked={opts.show_header && opts.show_model} disabled={!opts.show_header} onChange={(v) => set("show_model", v)} label={t("share.model")} />
              <Checkbox checked={opts.show_footer} onChange={(v) => set("show_footer", v)} label={t("share.footer")} />
              <Checkbox checked={opts.redact_paths} onChange={(v) => set("redact_paths", v)} label={t("share.redact")} />
            </div>
          </div>
        </div>

        <div className="share-preview" aria-busy={!page && !error && !none}>
          {none ? (
            <p className="share-preview-note">{t("share.nothing")}</p>
          ) : error ? (
            <p className="share-preview-note backup-error">{error}</p>
          ) : page ? (
            // Scripts run in an origin of their own, like in the finished file.
            <iframe title={t("share.preview")} sandbox="allow-scripts" srcDoc={page.html} />
          ) : (
            <p className="share-preview-note" role="status">
              <Spinner size={14} /> {t("share.previewing")}
            </p>
          )}
        </div>
      </div>
      <p className="share-note">{t("share.always")}</p>

      <div className="share-actions">
        <button type="button" className="btn primary" disabled={!ready} onClick={() => void copyPng(draw, `${stem}.png`)}>
          {busy === "copyPng" ? <Spinner size={12} /> : <CopyIcon size={13} />}
          {t("share.copyPng")}
        </button>
        <button type="button" className="btn" disabled={!ready} onClick={() => void savePng(draw, `${stem}.png`)}>
          {busy === "png" ? <Spinner size={12} /> : <DownloadIcon size={13} />}
          {t("share.png")}
        </button>
        <button type="button" className="btn" disabled={!ready} onClick={() => page && saveText(page.html, `${stem}.html`, "text/html")}>
          <DownloadIcon size={13} />
          {t("share.html")}
        </button>
        <button
          type="button"
          className="btn"
          disabled={busy !== null || !turns || none}
          onClick={() =>
            void run("md", async () => {
              const text = await sessions.exportMarkdown(sessionId, { turns: picked, redact: opts.redact_paths, includeThinking: opts.include_thinking, includeTools: opts.tools !== "hide" });
              saveText(text, `${stem}.md`, "text/markdown");
            })
          }
        >
          {busy === "md" ? <Spinner size={12} /> : <DownloadIcon size={13} />}
          {t("share.md")}
        </button>
      </div>
      {isPrivateSession(sessionId) ? <p className="share-note">{t("share.privateNoLink")}</p> : <LinkMaker source={() => page?.source ?? null} disabled={!ready} />}
      {stage && <WidgetStage {...stage} />}
    </Modal>
  );
}
