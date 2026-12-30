import { token, type ThemeName } from "../../theme/ThemeProvider";
import type { CanvasThemeTokens } from "./srcdoc";

/** The theme colors handed to sandboxed canvases, widgets and Library artifacts. */
export function readThemeTokens(mode: "light" | "dark", theme: ThemeName): CanvasThemeTokens {
  const dark = mode === "dark";
  return {
    bg: token("--bg-canvas", mode, theme) || (dark ? "#161616" : "#FFFFFF"),
    surface: token("--bg-surface", mode, theme) || (dark ? "#1C1C1C" : "#FAFAFB"),
    text: token("--text-primary", mode, theme) || (dark ? "#F4F4F3" : "#18181B"),
    textSecondary: token("--text-secondary", mode, theme) || (dark ? "#B4B4BC" : "#52525B"),
    textMuted: token("--text-muted", mode, theme) || (dark ? "#7A7A82" : "#8E8E93"),
    border: token("--border-default", mode, theme) || (dark ? "rgba(255,255,255,0.12)" : "rgba(0,0,0,0.12)"),
    accent: token("--accent", mode, theme) || (dark ? "#5FA987" : "#2F6B52"),
    ok: token("--ok", mode, theme) || (dark ? "#6FCF97" : "#1F7A4C"),
    warn: token("--warn", mode, theme) || (dark ? "#F2C94C" : "#B45309"),
    danger: token("--danger", mode, theme) || (dark ? "#F87171" : "#DC2626"),
  };
}
