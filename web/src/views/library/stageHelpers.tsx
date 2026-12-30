import type { Ref } from "react";
import type { LibraryItemDetail } from "../../api";
import { ArrowLeftIcon, MaximizeIcon, MinimizeIcon, SidebarIcon, Spinner, XIcon } from "../../brand/Icons";
import type { CanvasThemeTokens } from "../../components/canvas/srcdoc";
import { useT } from "../../i18n";
import { token, type ThemeName } from "../../theme/ThemeProvider";

export function readThemeTokens(mode: "light" | "dark", theme: ThemeName): CanvasThemeTokens {
  const dark = mode === "dark";
  return {
    bg: token("--bg-canvas", mode, theme) || (dark ? "#141416" : "#FFFFFF"),
    surface: token("--bg-surface", mode, theme) || (dark ? "#1A1A1D" : "#FAFAFB"),
    text: token("--text-primary", mode, theme) || (dark ? "#F4F4F5" : "#18181B"),
    textSecondary: token("--text-secondary", mode, theme) || (dark ? "#B4B4BC" : "#52525B"),
    textMuted: token("--text-muted", mode, theme) || (dark ? "#7A7A82" : "#8E8E93"),
    border: token("--border-default", mode, theme) || (dark ? "rgba(255,255,255,0.12)" : "rgba(0,0,0,0.12)"),
    accent: token("--accent", mode, theme) || (dark ? "#5FA987" : "#2F6B52"),
  };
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
