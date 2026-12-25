import { token, type Mode } from "../theme/ThemeProvider";

/** Colors and type of a diagram, from the design tokens of the app's mode or of `mode`. */
export function diagramTheme(dark: boolean, mode?: Mode) {
  const surface = token("--bg-surface", mode) || (dark ? "#1A1A1D" : "#FAFAFB");
  const elevated = token("--bg-elevated", mode) || (dark ? "#1E1E24" : "#FFFFFF");
  const border = token("--border-default", mode) || (dark ? "#3F3F46" : "#D4D4D8");
  const text = token("--text-primary", mode) || (dark ? "#F4F4F5" : "#18181B");
  const textSec = token("--text-secondary", mode) || (dark ? "#B4B4BB" : "#52525B");
  const muted = token("--text-muted", mode) || (dark ? "#7A7A82" : "#8E8E93");
  const accent = token("--accent", mode) || (dark ? "#5FA987" : "#2F6B52");

  return {
    // Mermaid picks readable label colors from the backgrounds, so they are the real ones.
    background: surface,
    darkMode: dark,
    // The resolved family: Mermaid drops `var()` here and falls back to its own font.
    fontFamily: token("--font", mode) || "Inter, system-ui, sans-serif",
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
