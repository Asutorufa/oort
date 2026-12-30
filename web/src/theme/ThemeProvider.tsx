import { createContext, useContext, useEffect, useLayoutEffect, useMemo, useState, type HTMLAttributes, type ReactNode, type Ref } from "react";

export type ThemeName = "forest" | "observatory" | "terracotta" | "lunar" | "native";
export type Mode = "light" | "dark";
export type ModePreference = Mode | "system";
/** Light-mode tone of the shell, sidebars and sub-surfaces. */
export type SurfaceName = "crisp" | "mist" | "tinted";

export const THEMES: { id: ThemeName; label: "theme.forest" | "theme.observatory" | "theme.terracotta" | "theme.lunar" | "theme.native" }[] = [
  { id: "forest", label: "theme.forest" },
  { id: "observatory", label: "theme.observatory" },
  { id: "terracotta", label: "theme.terracotta" },
  { id: "lunar", label: "theme.lunar" },
  { id: "native", label: "theme.native" },
];

export const SURFACES: { id: SurfaceName; label: "surface.crisp" | "surface.mist" | "surface.tinted" }[] = [
  { id: "crisp", label: "surface.crisp" },
  { id: "mist", label: "surface.mist" },
  { id: "tinted", label: "surface.tinted" },
];

const THEME_KEY = "oort.theme";
const SURFACE_KEY = "oort.surface";
const MODE_KEY = "oort.mode";
const DARK_QUERY = "(prefers-color-scheme: dark)";

interface ThemeCtx {
  /** In an `AccentScope`, that of the scope. */
  theme: ThemeName;
  /** This part of the app has a theme of its own. */
  scoped?: boolean;
  /** The mode in effect (`system` resolved). */
  mode: Mode;
  modePreference: ModePreference;
  surface: SurfaceName;
  setTheme: (t: ThemeName) => void;
  setModePreference: (m: ModePreference) => void;
  setSurface: (s: SurfaceName) => void;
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

function initialSurface(): SurfaceName {
  const saved = localStorage.getItem(SURFACE_KEY);
  return SURFACES.find((s) => s.id === saved)?.id ?? "tinted";
}

/** Theme, light/dark mode and shell & surface tone, persisted in localStorage and applied to <html>. */
export function ThemeProvider({ children }: { children: ReactNode }) {
  const [theme, setThemeState] = useState<ThemeName>(initialTheme);
  const [modePreference, setModeState] = useState<ModePreference>(initialMode);
  const [surface, setSurfaceState] = useState<SurfaceName>(initialSurface);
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
    el.dataset.surface = surface;
    // Sync mobile browser & PWA status bar color with the active chrome surface.
    const chrome = getComputedStyle(el).getPropertyValue("--bg-canvas").trim() || (mode === "dark" ? "#161616" : "#FFFFFF");
    let meta = document.querySelector<HTMLMetaElement>('meta[name="theme-color"]');
    if (!meta) {
      meta = document.createElement("meta");
      meta.name = "theme-color";
      document.head.appendChild(meta);
    }
    meta.content = chrome;
    const appleStatus = document.querySelector<HTMLMetaElement>('meta[name="apple-mobile-web-app-status-bar-style"]');
    if (appleStatus) appleStatus.content = mode === "dark" ? "black-translucent" : "default";
  }, [theme, mode, surface]);

  const value: ThemeCtx = {
    theme,
    mode,
    modePreference,
    surface,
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
    setSurface: (s) => {
      localStorage.setItem(SURFACE_KEY, s);
      document.documentElement.dataset.surface = s;
      setSurfaceState(s);
    },
  };
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useTheme(): ThemeCtx {
  const v = useContext(Ctx);
  if (!v) throw new Error("useTheme outside ThemeProvider");
  return v;
}

/** Draws its children in `mode`, whatever the app is in: pictures for sharing (#305). */
export function ThemeScope({ mode, className, children }: { mode: Mode; className?: string; children: ReactNode }) {
  const outer = useTheme();
  const value = useMemo(() => ({ ...outer, mode }), [outer, mode]);
  return (
    <Ctx.Provider value={value}>
      <div className={`theme-scope ${className ?? ""}`} data-theme={outer.theme} data-mode={mode} data-surface={outer.surface}>
        {children}
      </div>
    </Ctx.Provider>
  );
}

/** Tells its children that they are in the theme `accent` (#309); without one, in that of the app. */
export function AccentProvider({ accent, children }: { accent?: string | null; children: ReactNode }) {
  const outer = useTheme();
  const theme = THEMES.find((t) => t.id === accent)?.id;
  const value = useMemo(() => (theme ? { ...outer, theme, scoped: true } : outer), [outer, theme]);
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

/**
 * The attributes that color an element like the scope it belongs to: for the root of a scope, and
 * for layers opened in one, which portals put on the body. None where the app's theme holds.
 */
export function useScopeLook(): { "data-theme"?: ThemeName; "data-mode"?: Mode; "data-surface"?: SurfaceName } {
  const { scoped, theme, mode, surface } = useTheme();
  return scoped ? { "data-theme": theme, "data-mode": mode, "data-surface": surface } : {};
}

function ScopeRoot(props: HTMLAttributes<HTMLDivElement> & { ref?: Ref<HTMLDivElement> }) {
  return <div {...props} {...useScopeLook()} />;
}

/** A part of the app in a theme of its own, such as the chat with a bot. */
export function AccentScope({ accent, ...props }: { accent?: string | null } & HTMLAttributes<HTMLDivElement> & { ref?: Ref<HTMLDivElement> }) {
  return (
    <AccentProvider accent={accent}>
      <ScopeRoot {...props} />
    </AccentProvider>
  );
}

/**
 * What <html> says about the appearance now, but in `mode` (and `theme`, in an `AccentScope`): for
 * pages made outside of the app.
 */
export function currentLook(mode: Mode, theme?: ThemeName) {
  const { dataset, lang } = document.documentElement;
  return { mode, theme: theme ?? dataset.theme ?? "forest", surface: dataset.surface ?? "tinted", lang: lang || "en" };
}

/**
 * Reads a token's value (for charts that need concrete colors), of the app's mode and theme or of
 * `mode` and `theme`. What can stand in an `AccentScope` has to name the theme it is in.
 */
export function token(name: string, mode?: Mode, theme?: ThemeName): string {
  const root = document.documentElement;
  if ((!mode || mode === root.dataset.mode) && (!theme || theme === root.dataset.theme)) return getComputedStyle(root).getPropertyValue(name).trim();
  const probe = document.createElement("div");
  Object.assign(probe.dataset, { theme: theme ?? root.dataset.theme, surface: root.dataset.surface, mode: mode ?? root.dataset.mode });
  root.appendChild(probe);
  const value = getComputedStyle(probe).getPropertyValue(name).trim();
  probe.remove();
  return value;
}
