import type { Ref } from "react";
import type { LibraryItemDetail } from "../../api";
import { ArrowLeftIcon, MaximizeIcon, MinimizeIcon, SidebarIcon, Spinner, XIcon } from "../../brand/Icons";
import { navigate } from "../../hooks/useHashRoute";
import { useT } from "../../i18n";
import { NEW_DRAFT, updateDraft } from "../../lib/drafts";
import { setPendingChatLibraryItem } from "../../lib/libraryChat";

/** Takes an item to a new chat: mentioned in its draft, and open beside it. */
export function openInNewChat(id: string, text?: string) {
  const ref = `library:${id}`;
  setPendingChatLibraryItem(id);
  updateDraft(NEW_DRAFT, (cur) => ({
    ...(text ? { text } : {}),
    mentions: cur.mentions.includes(ref) ? cur.mentions : [...cur.mentions, ref],
  }));
  navigate("chat", "new");
}

/** A selected passage as the label of a link to it. */
export function linkLabel(text: string): string {
  const line = text.replace(/\s+/g, " ").trim();
  return line.length > 40 ? `${line.slice(0, 39)}…` : line;
}

export function extForKind(kind: LibraryItemDetail["kind"]): string {
  switch (kind) {
    case "html":
      return "html";
    case "svg":
      return "svg";
    case "mermaid":
      return "mmd";
    default:
      return "md";
  }
}

export function LibraryStageEmpty({
  stageRef,
  rootClass,
  embedded,
  navCollapsed,
  maximized,
  onToggleNav,
  onToggleMaximize,
  onCloseEmbedded,
}: {
  stageRef?: Ref<HTMLElement>;
  rootClass: string;
  embedded: boolean;
  navCollapsed: boolean;
  maximized: boolean;
  onToggleNav?: () => void;
  onToggleMaximize?: () => void;
  onCloseEmbedded?: () => void;
}) {
  const t = useT();
  return (
    <main ref={stageRef} className={rootClass}>
      <div className="lib-stage-bar">
        <div className="lib-stage-left">
          {embedded ? (
            <button
              type="button"
              className="btn ghost canvas-mobile-back"
              onClick={onCloseEmbedded}
              aria-label={t("common.close")}
            >
              <ArrowLeftIcon size={15} />
            </button>
          ) : (
            <button
              type="button"
              className={`insp-icon ${navCollapsed ? "on" : ""}`}
              title={t("lib.toggleNav")}
              aria-label={t("lib.toggleNav")}
              onClick={onToggleNav}
            >
              <SidebarIcon size={14} />
            </button>
          )}
        </div>
        <div className="lib-stage-right">
          {embedded ? (
            <button
              type="button"
              className="insp-icon"
              title={t("common.close")}
              aria-label={t("common.close")}
              onClick={onCloseEmbedded}
            >
              <XIcon size={15} />
            </button>
          ) : (
            <button
              type="button"
              className={`insp-icon ${maximized ? "on" : ""}`}
              title={maximized ? t("lib.restoreLayout") : t("lib.maximize")}
              aria-label={maximized ? t("lib.restoreLayout") : t("lib.maximize")}
              onClick={onToggleMaximize}
            >
              {maximized ? <MinimizeIcon size={14} /> : <MaximizeIcon size={14} />}
            </button>
          )}
        </div>
      </div>
      <div className="lib-empty">{embedded ? <Spinner size={16} /> : t("lib.emptyStage")}</div>
    </main>
  );
}
