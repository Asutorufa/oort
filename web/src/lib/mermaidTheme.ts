import { token, type Mode, type ThemeName } from "../theme/ThemeProvider";

/** Colors and type of a diagram, from the design tokens of the app's mode and theme or of `mode` and `theme`. */
export function diagramTheme(dark: boolean, mode?: Mode, theme?: ThemeName) {
  const surface = token("--bg-surface", mode, theme) || (dark ? "#1A1A1D" : "#FAFAFB");
  const elevated = token("--bg-elevated", mode, theme) || (dark ? "#1E1E24" : "#FFFFFF");
  const border = token("--border-default", mode, theme) || (dark ? "#3F3F46" : "#D4D4D8");
  const text = token("--text-primary", mode, theme) || (dark ? "#F4F4F5" : "#18181B");
  const textSec = token("--text-secondary", mode, theme) || (dark ? "#B4B4BB" : "#52525B");
  const muted = token("--text-muted", mode, theme) || (dark ? "#7A7A82" : "#8E8E93");
  const accent = token("--accent", mode, theme) || (dark ? "#5FA987" : "#2F6B52");

  return {
    // Mermaid picks readable label colors from the backgrounds, so they are the real ones.
    background: surface,
    darkMode: dark,
    // The resolved family: Mermaid drops `var()` here and falls back to its own font.
    fontFamily: token("--font", mode, theme) || "Inter, system-ui, sans-serif",
    fontSize: "13px",
    primaryColor: surface,
    primaryTextColor: text,
    primaryBorderColor: border,
    secondaryColor: elevated,
    secondaryTextColor: textSec,
    secondaryBorderColor: border,
    tertiaryColor: elevated,
    tertiaryTextColor: text,
    tertiaryBorderColor: border,
    lineColor: muted,
    textColor: text,
    mainBkg: surface,
    nodeBorder: border,
    clusterBkg: elevated,
    clusterBorder: border,
    edgeLabelBackground: surface,
    actorBkg: surface,
    actorBorder: border,
    actorTextColor: text,
    actorLineColor: muted,
    signalColor: text,
    signalTextColor: text,
    noteBkgColor: elevated,
    noteBorderColor: border,
    noteTextColor: text,
    activeTaskBkgColor: accent,
    activeTaskBorderColor: accent,
    sectionBkgColor: surface,
    altSectionBkgColor: elevated,
  };
}
