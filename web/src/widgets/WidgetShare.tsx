import { createContext, useContext, useRef, useState } from "react";
import { share } from "../api/share";
import type { WidgetSpec } from "../api/types";
import { CopyIcon, DownloadIcon, ShareIcon, Spinner } from "../brand/Icons";
import { useShareActions } from "../components/share/useShareActions";
import { Popover } from "../components/ui";
import { useT } from "../i18n";
import { drawCanvas } from "../lib/share/canvas";
import { captureElement, elementToSvg } from "../lib/share/capture";
import { saveText } from "../lib/share/save";
import { fileStem } from "../lib/share/sources";
import { currentLook, token, useTheme } from "../theme/ThemeProvider";

/** The chat whose cards can be shared; `false` where they cannot (inside of a shared picture). */
export const WidgetShareContext = createContext<string | false>(false);
/** What a card shows, for its share menu. */
export const WidgetSpecContext = createContext<WidgetSpec | null>(null);

/** Markup of a card that is a page of its own. */
function markup(spec: WidgetSpec): { kind: "html" | "svg"; content: string } | null {
  if (spec.widget_type !== "inline_html" && spec.widget_type !== "inline_svg") return null;
  const kind = spec.widget_type === "inline_svg" ? "svg" : "html";
  const content = spec.data[kind] ?? spec.data.content;
  return typeof content === "string" ? { kind, content } : null;
}

/** Copy as PNG / download as HTML, in the corner of a card. */
export function WidgetShare() {
  const t = useT();
  const { mode, theme } = useTheme();
  const sessionId = useContext(WidgetShareContext);
  const spec = useContext(WidgetSpecContext);
  const anchor = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const { busy, run, copyPng } = useShareActions();
  if (sessionId === false || !spec) return null;

  const title = spec.title ?? "";
  const stem = fileStem(title, "card");
  const page = markup(spec);
  const card = () => {
    const el = anchor.current?.closest<HTMLElement>(".widget-card");
    if (!el) throw new Error("card");
    return el;
  };
  const inline = (kind: "html" | "svg", content: string) => ({ type: "inline" as const, session_id: sessionId, title, kind, content, look: currentLook(mode, theme) });
  const draw = async () => {
    if (!page) return captureElement(card(), token("--bg-canvas", mode, theme));
    return drawCanvas(inline(page.kind, page.content), mode, Math.round(card().getBoundingClientRect().width), theme);
  };
  const saveHtml = () =>
    run("html", async () => {
      if (page) return saveText(await share.html(inline(page.kind, page.content)), `${stem}.html`, "text/html");
      // Other cards are drawn by the app: their file is what they look like now. An SVG page makes
      // its picture fit the window, an HTML page scrolls when it is wider.
      const { svg, width } = await elementToSvg(card());
      const wide = width > card().getBoundingClientRect().width + 1;
      saveText(await share.html(inline(wide ? "html" : "svg", svg)), `${stem}.html`, "text/html");
    });
  const pick = (action: () => unknown) => () => {
    setOpen(false);
    void action();
  };

  return (
    <span className="widget-share" data-share-skip="">
      <button ref={anchor} type="button" className={`insp-icon ${open ? "on" : ""}`} disabled={busy !== null} onClick={() => setOpen((o) => !o)} aria-haspopup="menu" aria-expanded={open} aria-label={t("share.widget")} title={t("share.widget")}>
        {busy ? <Spinner size={13} /> : <ShareIcon size={13} />}
      </button>
      <Popover anchor={anchor} open={open} onClose={() => setOpen(false)} placement="bottom" align="end" className="menu-pop" role="menu">
        <div className="menu-list">
          <button type="button" role="menuitem" className="menu-item" onClick={pick(() => copyPng(draw, `${stem}.png`))}>
            <span className="menu-item-icon">
              <CopyIcon size={14} />
            </span>
            <span className="menu-item-label">{t("share.widget.copyPng")}</span>
          </button>
          <button type="button" role="menuitem" className="menu-item" onClick={pick(saveHtml)}>
            <span className="menu-item-icon">
              <DownloadIcon size={14} />
            </span>
            <span className="menu-item-label">{t("share.widget.html")}</span>
          </button>
        </div>
      </Popover>
    </span>
  );
}
