import { createContext, useContext, useEffect, useLayoutEffect, useState, type ReactNode } from "react";

export type ThemeName = "forest" | "terracotta" | "lunar";
export type Mode = "light" | "dark";
export type ModePreference = Mode | "system";

export const THEMES: { id: ThemeName; label: "theme.forest" | "theme.terracotta" | "theme.lunar" }[] = [
  { id: "forest", label: "theme.forest" },
  { id: "terracotta", label: "theme.terracotta" },
  { id: "lunar", label: "theme.lunar" },
];

const THEME_KEY = "oort.theme";
const MODE_KEY = "oort.mode";
const DARK_QUERY = "(prefers-color-scheme: dark)";

interface ThemeCtx {
  theme: ThemeName;
  /** The mode in effect (`system` resolved). */
  mode: Mode;
  modePreference: ModePreference;
  setTheme: (t: ThemeName) => void;
  setModePreference: (m: ModePreference) => void;
}

const Ctx = createContext<ThemeCtx | null>(null);

function initialMode(): ModePreference {
  const saved = localStorage.getItem(MODE_KEY);
  return saved === "light" || saved === "dark" ? saved : "system";
}

const systemDark = () => window.matchMedia?.(DARK_QUERY).matches ?? false;

function initialTheme(): ThemeName {
  // Anything else, including the retired violet preset, is the default.
  const saved = localStorage.getItem(THEME_KEY);
  return THEMES.find((t) => t.id === saved)?.id ?? "forest";
}

/** Theme and light/dark mode, persisted in localStorage and applied to <html>. */
export function ThemeProvider({ children }: { children: ReactNode }) {
  const [theme, setThemeState] = useState<ThemeName>(initialTheme);
  const [modePreference, setModeState] = useState<ModePreference>(initialMode);
  const [dark, setDark] = useState(systemDark);
  const mode: Mode = modePreference === "system" ? (dark ? "dark" : "light") : modePreference;

  useEffect(() => {
    const query = window.matchMedia?.(DARK_QUERY);
    if (!query) return;
    const onChange = () => setDark(query.matches);
    query.addEventListener("change", onChange);
    return () => query.removeEventListener("change", onChange);
  }, []);

  useLayoutEffect(() => {
    const el = document.documentElement;
    el.dataset.theme = theme;
    el.dataset.mode = mode;
    // Sync mobile browser & PWA status bar color with the active chrome surface.
    const surface = getComputedStyle(el).getPropertyValue("--bg-canvas").trim() || (mode === "dark" ? "#141416" : "#FFFFFF");
    let meta = document.querySelector<HTMLMetaElement>('meta[name="theme-color"]');
    if (!meta) {
      meta = document.createElement("meta");
      meta.name = "theme-color";
      document.head.appendChild(meta);
    }
    meta.content = surface;
    const appleStatus = document.querySelector<HTMLMetaElement>('meta[name="apple-mobile-web-app-status-bar-style"]');
    if (appleStatus) appleStatus.content = mode === "dark" ? "black-translucent" : "default";
  }, [theme, mode]);

  const value: ThemeCtx = {
    theme,
    mode,
    modePreference,
    setTheme: (t) => {
      localStorage.setItem(THEME_KEY, t);
      document.documentElement.dataset.theme = t;
      setThemeState(t);
    },
    setModePreference: (m) => {
      localStorage.setItem(MODE_KEY, m);
      document.documentElement.dataset.mode = m === "system" ? (systemDark() ? "dark" : "light") : m;
      setModeState(m);
    },
  };
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useTheme(): ThemeCtx {
  const v = useContext(Ctx);
  if (!v) throw new Error("useTheme outside ThemeProvider");
  return v;
}

/** Reads a token's current value (for charts that need concrete colors). */
export function token(name: string): string {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}
