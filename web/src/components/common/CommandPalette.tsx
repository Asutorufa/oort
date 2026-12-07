import { motion } from "motion/react";
import { useStickerExcerpt } from "../stickers/store";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { errorText, presets as presetsApi, sessions as sessionsApi } from "../../api";
import type { Preset, SessionSearchResult, SessionSummary } from "../../api/types";
import { workspaces as workspacesApi, type RecentWorkspace } from "../../api/workspaces";
import {
  ArchiveIcon,
  ArrowLeftIcon,
  CheckIcon,
  ChevronRightIcon,
  CubeIcon,
  TerminalIcon,
  FolderIcon,
  LayersIcon,
  ModelIcon,
  MoonIcon,
  PinIcon,
  PlusIcon,
  SearchIcon,
  SettingsIcon,
  SparkIcon,
  Spinner,
  StarIcon,
  StopIcon,
  SunIcon,
  ToolIcon,
} from "../../brand/Icons";
import { navigate } from "../../hooks/useHashRoute";
import { useI18n } from "../../i18n";
import { modelList } from "../../lib/modelList";
import { backdrop, dialog } from "../../lib/motion";
import { loadChatDefaults, updateChatDefaults } from "../../lib/chatDefaults";
import { isImeComposing, SHORTCUTS, type KeyCombo } from "../../lib/shortcuts";
import { useTheme } from "../../theme/ThemeProvider";
import { baseName } from "../workspace/paths";
import { KeycapGroup } from "./ShortcutsDialog";
import { useToast } from "./Toast";

/** Imperative bridge exposed by the active `Session` view to the global command palette & shortcuts. */
export interface ActiveSessionHandle {
  sessionId: string;
  providerId: string | null;
  currentModel: string;
  busy: boolean;
  hasWorkspace: boolean;
  inspectorOpen: boolean;
  changesOpen: boolean;
  bgTasksOpen: boolean;
  toggleInspector: () => void;
  toggleChanges: () => void;
  toggleBgTasks: () => void;
  /** Present when the chat can open a terminal (#107). */
  terminalOpen?: boolean;
  toggleTerminal?: () => void;
  toggleCanvas?: () => void;
  compact: () => void;
  stop: () => void;
  switchModel: (model: string) => Promise<void>;
}

type SubMenu = null | "models" | "presets" | "workspaces";
type PrefixMode = "all" | "actions" | "search" | "workspaces";

interface PaletteItem {
  id: string;
  section: string;
  label: string;
  sublabel?: string;
  snippet?: string;
  searchQuery?: string;
  badge?: string;
  meta?: string;
  icon: ReactNode;
  combo?: KeyCombo;
  hasSubmenu?: boolean;
  checked?: boolean;
  starred?: boolean;
  keywords?: string;
  onSelect: () => void | Promise<void>;
}

/** Lightweight fuzzy score: higher is better, `null` means no match. */
function fuzzyScore(text: string, query: string): number | null {
  const q = query.trim().toLowerCase();
  if (!q) return 0;
  const hay = text.toLowerCase();
  if (hay === q) return 1000;
  if (hay.startsWith(q)) return 800 - hay.length * 0.01;
  const idx = hay.indexOf(q);
  if (idx >= 0) {
    const wordStart = idx === 0 || /[\s/_.-]/.test(hay[idx - 1]);
    return (wordStart ? 600 : 400) - idx * 0.5;
  }
  let qi = 0;
  let score = 100;
  let prev = -1;
  for (let i = 0; i < hay.length && qi < q.length; i++) {
    if (hay[i] === q[qi]) {
      if (prev >= 0) score -= (i - prev - 1) * 1.5;
      if (i === 0 || /[\s/_.-]/.test(hay[i - 1])) score += 8;
      prev = i;
      qi++;
    }
  }
  return qi === q.length ? Math.max(1, score) : null;
}

/** Highlights query terms inside an FTS5 search snippet without raw HTML injection. */
function HighlightedSnippet({ text: raw, query }: { text: string; query: string }) {
  const text = useStickerExcerpt()(raw);
  const terms = query
    .trim()
    .split(/\s+/)
    .filter((w) => w.length >= 2)
    .map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  if (terms.length === 0) return <>{text}</>;
  const re = new RegExp(`(${terms.join("|")})`, "gi");
  const parts = text.split(re);
  return (
    <>
      {parts.map((part, i) =>
        i % 2 === 1 ? (
          <mark key={i} className="cmdk-mark">
            {part}
          </mark>
        ) : (
          <span key={i}>{part}</span>
        ),
      )}
    </>
  );
}

const MODE_PREFIX: Record<PrefixMode, string> = {
  all: "",
  actions: ">",
  search: "/",
  workspaces: "@",
};
const MODE_CYCLE: PrefixMode[] = ["all", "actions", "search", "workspaces"];

export function CommandPalette({
  sessions,
  activeSession,
  onClose,
  onListChanged,
  onOpenSettings,
  onOpenShortcuts,
}: {
  sessions: SessionSummary[];
  activeSession: ActiveSessionHandle | null;
  onClose: () => void;
  onListChanged: () => void;
  onOpenSettings: () => void;
  onOpenShortcuts: () => void;
}) {
  const { t, fmt } = useI18n();
  const { mode, setModePreference } = useTheme();
  const toast = useToast();

  const [rawInput, setRawInput] = useState("");
  const [subMenu, setSubMenu] = useState<SubMenu>(null);
  const [activeIndex, setActiveIndex] = useState(0);

  const [recentWorkspaces, setRecentWorkspaces] = useState<RecentWorkspace[]>([]);
  const [presets, setPresets] = useState<Preset[]>([]);
  const [models, setModels] = useState<string[]>([]);
  const [loadingModels, setLoadingModels] = useState(false);

  const [ftsResults, setFtsResults] = useState<SessionSearchResult[]>([]);
  const [ftsLoading, setFtsLoading] = useState(false);

  const inputRef = useRef<HTMLInputElement>(null);
  const itemRefs = useRef<Record<string, HTMLButtonElement | null>>({});

  // Focus the search input immediately on mount & when switching sub-menus.
  useEffect(() => {
    inputRef.current?.focus();
  }, [subMenu]);

  // Parse leading prefix when in root view.
  const { prefixMode, query } = useMemo<{ prefixMode: PrefixMode; query: string }>(() => {
    if (subMenu !== null) return { prefixMode: "all", query: rawInput.trim() };
    if (rawInput.startsWith(">")) return { prefixMode: "actions", query: rawInput.slice(1).trim() };
    if (rawInput.startsWith("/")) return { prefixMode: "search", query: rawInput.slice(1).trim() };
    if (rawInput.startsWith("@")) return { prefixMode: "workspaces", query: rawInput.slice(1).trim() };
    return { prefixMode: "all", query: rawInput.trim() };
  }, [rawInput, subMenu]);

  // Load recent workspaces and presets once when the palette opens.
  useEffect(() => {
    let live = true;
    workspacesApi
      .recent()
      .then((res) => {
        if (live) setRecentWorkspaces(res);
      })
      .catch(() => {});
    presetsApi
      .list()
      .then((res) => {
        if (live) setPresets(res);
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, []);

  // Load provider models from cache when entering the `models` sub-menu.
  const providerId = activeSession?.providerId ?? null;
  useEffect(() => {
    if (subMenu !== "models" || !providerId) return;
    let live = true;
    setLoadingModels(true);
    modelList(providerId)
      .then((list) => {
        if (live) setModels(list);
      })
      .catch(() => {
        if (live) setModels([]);
      })
      .finally(() => {
        if (live) setLoadingModels(false);
      });
    return () => {
      live = false;
    };
  }, [subMenu, providerId]);

  // Debounced FTS5 full-text search in `/` prefix mode.
  useEffect(() => {
    if (subMenu !== null || prefixMode !== "search") {
      setFtsResults([]);
      setFtsLoading(false);
      return;
    }
    if (!query) {
      setFtsResults([]);
      setFtsLoading(false);
      return;
    }
    let live = true;
    setFtsLoading(true);
    const timer = window.setTimeout(() => {
      sessionsApi
        .search(query, 20)
        .then((res) => {
          if (live) setFtsResults(res);
        })
        .catch(() => {
          if (live) setFtsResults([]);
        })
        .finally(() => {
          if (live) setFtsLoading(false);
        });
    }, 180);
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [subMenu, prefixMode, query]);

  const startSessionInWorkspace = useCallback(
    async (wsPath: string) => {
      onClose();
      try {
        const saved = loadChatDefaults();
        const groups = saved.groups.includes("workspace") ? saved.groups : [...saved.groups, "workspace"];
        // The welcome screen then offers this local folder as the last-used one.
        updateChatDefaults({
          wsMode: "single",
          projectId: null,
          groups,
          workspaceHost: "",
          workspaces: { ...saved.workspaces, "": wsPath },
        });
        const created = await sessionsApi.create({
          builtin_groups: groups,
          workspace_root: wsPath,
        });
        onListChanged();
        navigate("chat", created.id);
        toast(t("cmdk.workspaceCreated", { name: baseName(wsPath) }));
      } catch (e) {
        toast(errorText(e), "error");
      }
    },
    [onClose, onListChanged, toast, t],
  );

  const startSessionWithPreset = useCallback(
    async (preset: Preset) => {
      onClose();
      try {
        const created = await sessionsApi.create({ preset_id: preset.id });
        onListChanged();
        navigate("chat", created.id);
        toast(t("cmdk.presetCreated", { name: preset.name }));
      } catch (e) {
        toast(errorText(e), "error");
      }
    },
    [onClose, onListChanged, toast, t],
  );

  const openSubMenu = useCallback((next: SubMenu) => {
    setSubMenu(next);
    setRawInput("");
    setActiveIndex(0);
  }, []);

  /** The open chat as the list knows it (absent for subagent chats). */
  const current = activeSession ? sessions.find((s) => s.id === activeSession.sessionId) : undefined;
  const organize = useCallback(
    async (id: string, change: { pinned?: boolean; archived?: boolean }) => {
      onClose();
      try {
        await sessionsApi.patch(id, change);
        onListChanged();
      } catch (e) {
        toast(errorText(e), "error");
      }
    },
    [onClose, onListChanged, toast],
  );

  // Build quick actions list (context-aware based on activeSession).
  const quickActions = useMemo<PaletteItem[]>(() => {
    const list: PaletteItem[] = [
      {
        id: "action:new-chat",
        section: t("cmdk.section.actions"),
        label: t("cmdk.action.newChat"),
        icon: <PlusIcon size={15} />,
        combo: SHORTCUTS.newChat.combos[0],
        keywords: "new chat conversation start",
        onSelect: () => {
          onClose();
          navigate("chat", "new");
        },
      },
      {
        id: "action:new-chat-workspace",
        section: t("cmdk.section.actions"),
        label: t("cmdk.action.newChatWorkspace"),
        icon: <FolderIcon size={15} />,
        hasSubmenu: true,
        keywords: "workspace folder directory project repo",
        onSelect: () => openSubMenu("workspaces"),
      },
    ];

    if (activeSession) {
      list.push({
        id: "action:toggle-inspector",
        section: t("cmdk.section.actions"),
        label: t("cmdk.action.toggleInspector"),
        icon: <LayersIcon size={15} />,
        combo: SHORTCUTS.toggleInspector.combos[0],
        keywords: "inspector debug usage tokens trace",
        onSelect: () => {
          onClose();
          activeSession.toggleInspector();
        },
      });

      if (activeSession.hasWorkspace) {
        list.push({
          id: "action:toggle-changes",
          section: t("cmdk.section.actions"),
          label: t("cmdk.action.toggleChanges"),
          icon: <ToolIcon size={15} />,
          combo: SHORTCUTS.toggleChanges.combos[0],
          keywords: "git diff changes workspace status",
          onSelect: () => {
            onClose();
            activeSession.toggleChanges();
          },
        });
        list.push({
          id: "action:toggle-bg-tasks",
          section: t("cmdk.section.actions"),
          label: t("cmdk.action.toggleBgTasks"),
          icon: <CubeIcon size={15} />,
          keywords: "background tasks processes shell",
          onSelect: () => {
            onClose();
            activeSession.toggleBgTasks();
          },
        });
      }

      if (activeSession.toggleTerminal) {
        const toggleTerminal = activeSession.toggleTerminal;
        list.push({
          id: "action:toggle-terminal",
          section: t("cmdk.section.actions"),
          label: t("cmdk.action.toggleTerminal"),
          icon: <TerminalIcon size={15} />,
          combo: SHORTCUTS.toggleTerminal.combos[0],
          keywords: "terminal shell pty console ssh xterm",
          onSelect: () => {
            onClose();
            toggleTerminal();
          },
        });
      }

      if (activeSession.toggleCanvas) {
        const toggleCanvas = activeSession.toggleCanvas;
        list.push({
          id: "action:toggle-canvas",
          section: t("cmdk.section.actions"),
          label: t("cmdk.action.toggleCanvas"),
          icon: <LayersIcon size={15} />,
          keywords: "canvas preview artifact",
          onSelect: () => {
            onClose();
            toggleCanvas();
          },
        });
      }

      list.push({
        id: "action:compact",
        section: t("cmdk.section.actions"),
        label: t("cmdk.action.compact"),
        icon: <SparkIcon size={15} />,
        keywords: "compact summarize context memory",
        onSelect: () => {
          onClose();
          activeSession.compact();
          toast(t("cmdk.compactRequested"));
        },
      });

      if (activeSession.busy) {
        list.push({
          id: "action:stop",
          section: t("cmdk.section.actions"),
          label: t("cmdk.action.stop"),
          icon: <StopIcon size={15} />,
          combo: SHORTCUTS.stopGeneration.combos[0],
          keywords: "stop cancel abort generation loop",
          onSelect: () => {
            onClose();
            activeSession.stop();
            toast(t("cmdk.generationStopped"));
          },
        });
      }
    }

    if (current) {
      // A pin does not show on an archived chat.
      if (!current.archived) {
        list.push({
          id: "action:pin",
          section: t("cmdk.section.actions"),
          label: current.pinned ? t("cmdk.action.unpin") : t("cmdk.action.pin"),
          icon: <PinIcon size={15} />,
          keywords: "pin unpin keep top",
          onSelect: () => organize(current.id, { pinned: !current.pinned }),
        });
      }
      list.push({
        id: "action:archive",
        section: t("cmdk.section.actions"),
        label: current.archived ? t("cmdk.action.unarchive") : t("cmdk.action.archive"),
        icon: <ArchiveIcon size={15} />,
        keywords: "archive unarchive restore hide",
        onSelect: () => organize(current.id, { archived: !current.archived }),
      });
    }

    list.push(
      {
        id: "action:toggle-theme",
        section: t("cmdk.section.actions"),
        label: t("cmdk.action.toggleTheme"),
        icon: mode === "dark" ? <SunIcon size={15} /> : <MoonIcon size={15} />,
        keywords: "theme light dark appearance mode",
        onSelect: () => {
          const next = mode === "dark" ? "light" : "dark";
          setModePreference(next);
          toast(next === "light" ? t("cmdk.themeSwitchedLight") : t("cmdk.themeSwitchedDark"));
          onClose();
        },
      },
      {
        id: "action:open-settings",
        section: t("cmdk.section.actions"),
        label: t("cmdk.action.openSettings"),
        icon: <SettingsIcon size={15} />,
        combo: SHORTCUTS.toggleSettings.combos[0],
        keywords: "settings preferences providers config",
        onSelect: () => {
          onClose();
          onOpenSettings();
        },
      },
      {
        id: "action:shortcuts",
        section: t("cmdk.section.actions"),
        label: t("cmdk.action.shortcuts"),
        icon: <SparkIcon size={15} />,
        combo: SHORTCUTS.shortcutsHelp.combos[0],
        keywords: "keyboard shortcuts hotkeys help cheatsheet",
        onSelect: () => {
          onClose();
          onOpenShortcuts();
        },
      },
    );

    return list;
  }, [activeSession, current, organize, mode, setModePreference, onClose, onOpenSettings, onOpenShortcuts, openSubMenu, toast, t]);

  const modelPresetActions = useMemo<PaletteItem[]>(() => {
    const list: PaletteItem[] = [];
    if (activeSession?.providerId) {
      list.push({
        id: "action:switch-model",
        section: t("cmdk.section.modelsPresets"),
        label: t("cmdk.action.switchModel"),
        meta: activeSession.currentModel,
        icon: <ModelIcon size={15} />,
        hasSubmenu: true,
        keywords: "model switch llm change",
        onSelect: () => openSubMenu("models"),
      });
    }
    list.push({
      id: "action:start-preset",
      section: t("cmdk.section.modelsPresets"),
      label: t("cmdk.action.startPreset"),
      icon: <SparkIcon size={15} />,
      hasSubmenu: true,
      keywords: "preset template agent start",
      onSelect: () => openSubMenu("presets"),
    });
    return list;
  }, [activeSession, openSubMenu, t]);

  // Sorted workspaces (starred first, then most recently used).
  const sortedWorkspaces = useMemo(() => {
    return [...recentWorkspaces].sort((a, b) => {
      if (a.starred !== b.starred) return a.starred ? -1 : 1;
      return b.last_used_at.localeCompare(a.last_used_at);
    });
  }, [recentWorkspaces]);

  // Compute the flattened list of visible items for the current mode / sub-menu.
  const items = useMemo<PaletteItem[]>(() => {
    // Sub-menu: Switch active model
    if (subMenu === "models") {
      const current = activeSession?.currentModel ?? "";
      const candidates = models.length > 0 ? models : current ? [current] : [];
      const mapped: { item: PaletteItem; score: number }[] = [];
      for (const m of candidates) {
        const s = query ? fuzzyScore(m, query) : 0;
        if (s === null) continue;
        mapped.push({
          score: s,
          item: {
            id: `model:${m}`,
            section: t("cmdk.section.models"),
            label: m,
            icon: <ModelIcon size={15} />,
            checked: m === current,
            onSelect: async () => {
              onClose();
              if (activeSession && m !== current) {
                await activeSession.switchModel(m);
              }
            },
          },
        });
      }
      if (query) mapped.sort((a, b) => b.score - a.score);
      return mapped.map((x) => x.item);
    }

    // Sub-menu: Start new chat with Preset
    if (subMenu === "presets") {
      const mapped: { item: PaletteItem; score: number }[] = [];
      for (const p of presets) {
        const s = query ? fuzzyScore(`${p.name} ${p.description} ${p.model ?? ""}`, query) : 0;
        if (s === null) continue;
        mapped.push({
          score: s,
          item: {
            id: `preset:${p.id}`,
            section: t("cmdk.section.presets"),
            label: p.name,
            sublabel: p.description || undefined,
            meta: p.model || undefined,
            icon: <SparkIcon size={15} />,
            onSelect: () => startSessionWithPreset(p),
          },
        });
      }
      if (query) mapped.sort((a, b) => b.score - a.score);
      return mapped.map((x) => x.item);
    }

    // Sub-menu or `@` prefix mode: Workspaces
    if (subMenu === "workspaces" || prefixMode === "workspaces") {
      const mapped: { item: PaletteItem; score: number }[] = [];
      for (const ws of sortedWorkspaces) {
        const name = baseName(ws.path);
        const s = query ? fuzzyScore(`${name} ${ws.path}`, query) : 0;
        if (s === null) continue;
        mapped.push({
          score: s,
          item: {
            id: `ws:${ws.path}`,
            section: t("cmdk.section.workspaces"),
            label: name,
            sublabel: ws.path,
            badge: ws.is_git_repo ? "git" : undefined,
            starred: ws.starred,
            icon: ws.starred ? <StarIcon size={14} filled /> : <FolderIcon size={15} />,
            onSelect: () => startSessionInWorkspace(ws.path),
          },
        });
      }
      if (query) mapped.sort((a, b) => b.score - a.score);
      return mapped.map((x) => x.item);
    }

    // `/` prefix mode: FTS5 full-text search
    if (prefixMode === "search") {
      if (!query) return [];
      return ftsResults.map((hit) => ({
        id: `fts:${hit.id}`,
        section: t("cmdk.section.searchResults"),
        label: hit.title || t("common.untitled"),
        snippet: hit.snippet,
        searchQuery: query,
        badge: hit.archived ? t("cmdk.archivedBadge") : hit.lineage.workspace_root ? baseName(hit.lineage.workspace_root) : undefined,
        meta: fmt.relative(hit.updated_at),
        icon: <SearchIcon size={14} />,
        onSelect: () => {
          onClose();
          navigate("chat", hit.id);
        },
      }));
    }

    // `>` prefix mode: Actions & commands only
    if (prefixMode === "actions") {
      const allActions = [...quickActions, ...modelPresetActions];
      if (!query) return allActions;
      return allActions
        .map((item) => ({ item, score: fuzzyScore(`${item.label} ${item.keywords ?? ""}`, query) }))
        .filter((x): x is { item: PaletteItem; score: number } => x.score !== null)
        .sort((a, b) => b.score - a.score)
        .map((x) => x.item);
    }

    // Default mode (empty input): curated sections
    if (!query) {
      const recentItems: PaletteItem[] = sessions
        .filter((s) => !s.archived)
        .slice(0, 6)
        .map((s) => ({
        id: `session:${s.id}`,
        section: t("cmdk.section.recent"),
        label: s.title || t("common.untitled"),
        badge: s.lineage.workspace_root ? baseName(s.lineage.workspace_root) : undefined,
        meta: fmt.relative(s.updated_at),
        icon: s.failed ? (
          <span className="dot error" />
        ) : s.status === "running" ? (
          <span className="pulse" />
        ) : s.status === "needs_approval" ? (
          <span className="dot warn" />
        ) : (
          <span className="cmdk-session-dot" />
        ),
        onSelect: () => {
          onClose();
          navigate("chat", s.id);
        },
      }));

      return [...recentItems, ...quickActions, ...modelPresetActions];
    }

    // Default mode (non-empty fuzzy search across sessions, actions, models/presets, workspaces)
    const matchedSessions: { item: PaletteItem; score: number }[] = [];
    for (const s of sessions.filter((x) => !x.archived)) {
      const wsName = s.lineage.workspace_root ? baseName(s.lineage.workspace_root) : "";
      const score = fuzzyScore(`${s.title || t("common.untitled")} ${wsName}`, query);
      if (score === null) continue;
      matchedSessions.push({
        score,
        item: {
          id: `session:${s.id}`,
          section: t("cmdk.section.recent"),
          label: s.title || t("common.untitled"),
          badge: wsName || undefined,
          meta: fmt.relative(s.updated_at),
          icon: <span className="cmdk-session-dot" />,
          onSelect: () => {
            onClose();
            navigate("chat", s.id);
          },
        },
      });
    }
    matchedSessions.sort((a, b) => b.score - a.score);

    const matchedActions = [...quickActions, ...modelPresetActions]
      .map((item) => ({ item, score: fuzzyScore(`${item.label} ${item.keywords ?? ""}`, query) }))
      .filter((x): x is { item: PaletteItem; score: number } => x.score !== null)
      .sort((a, b) => b.score - a.score);

    const matchedWorkspaces: { item: PaletteItem; score: number }[] = [];
    for (const ws of sortedWorkspaces) {
      const name = baseName(ws.path);
      const score = fuzzyScore(`${name} ${ws.path}`, query);
      if (score === null) continue;
      matchedWorkspaces.push({
        score,
        item: {
          id: `ws:${ws.path}`,
          section: t("cmdk.section.workspaces"),
          label: name,
          sublabel: ws.path,
          badge: ws.is_git_repo ? "git" : undefined,
          starred: ws.starred,
          icon: ws.starred ? <StarIcon size={14} filled /> : <FolderIcon size={15} />,
          onSelect: () => startSessionInWorkspace(ws.path),
        },
      });
    }
    matchedWorkspaces.sort((a, b) => b.score - a.score);

    return [
      ...matchedSessions.slice(0, 8).map((x) => x.item),
      ...matchedActions.map((x) => x.item),
      ...matchedWorkspaces.slice(0, 5).map((x) => x.item),
    ];
  }, [
    subMenu,
    prefixMode,
    query,
    sessions,
    quickActions,
    modelPresetActions,
    models,
    presets,
    sortedWorkspaces,
    ftsResults,
    activeSession,
    onClose,
    startSessionInWorkspace,
    startSessionWithPreset,
    t,
    fmt,
  ]);

  // Clamp activeIndex when items change.
  useEffect(() => {
    setActiveIndex(0);
  }, [rawInput, subMenu, ftsResults.length]);

  const clampedIndex = items.length > 0 ? Math.min(activeIndex, items.length - 1) : -1;
  const activeItem = clampedIndex >= 0 ? items[clampedIndex] : null;
  const activeDomId = activeItem ? `cmdk-opt-${activeItem.id}` : undefined;

  // Keep the highlighted option scrolled into view.
  useEffect(() => {
    if (!activeItem) return;
    itemRefs.current[activeItem.id]?.scrollIntoView({ block: "nearest" });
  }, [activeItem]);

  const handleKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (isImeComposing(e.nativeEvent)) return;

    if (e.key === "ArrowDown") {
      e.preventDefault();
      if (items.length > 0) setActiveIndex((i) => (i + 1) % items.length);
      return;
    }
    if (e.key === "ArrowUp") {
      e.preventDefault();
      if (items.length > 0) setActiveIndex((i) => (i - 1 + items.length) % items.length);
      return;
    }
    if (e.key === "Enter") {
      e.preventDefault();
      if (activeItem) void activeItem.onSelect();
      return;
    }
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      if (subMenu !== null) {
        setSubMenu(null);
        setRawInput("");
      } else {
        onClose();
      }
      return;
    }
    if (e.key === "Backspace" && rawInput === "" && subMenu !== null) {
      e.preventDefault();
      setSubMenu(null);
      return;
    }
    if (e.key === "Tab" && subMenu === null) {
      e.preventDefault();
      const idx = MODE_CYCLE.indexOf(prefixMode);
      const next = MODE_CYCLE[(idx + 1) % MODE_CYCLE.length];
      setRawInput(MODE_PREFIX[next] + query);
    }
  };

  const placeholder =
    subMenu === "models"
      ? t("cmdk.placeholderModels")
      : subMenu === "presets"
        ? t("cmdk.placeholderPresets")
        : subMenu === "workspaces"
          ? t("cmdk.placeholderWorkspaces")
          : prefixMode === "actions"
            ? t("cmdk.placeholderActions")
            : prefixMode === "search"
              ? t("cmdk.placeholderSearch")
              : prefixMode === "workspaces"
                ? t("cmdk.placeholderWorkspaces")
                : t("cmdk.placeholder");

  const subMenuTitle =
    subMenu === "models"
      ? t("cmdk.section.models")
      : subMenu === "presets"
        ? t("cmdk.section.presets")
        : subMenu === "workspaces"
          ? t("cmdk.section.workspaces")
          : null;

  const emptyMessage =
    subMenu === "models"
      ? loadingModels
        ? t("cmdk.loadingModels")
        : t("cmdk.noModels")
      : subMenu === "presets"
        ? t("cmdk.noPresets")
        : subMenu === "workspaces" || prefixMode === "workspaces"
          ? t("cmdk.noWorkspaces")
          : prefixMode === "search"
            ? !query
              ? t("cmdk.searchHint")
              : ftsLoading
                ? t("cmdk.searching")
                : t("cmdk.empty")
            : t("cmdk.empty");

  // Group items preserving section order for rendering headers.
  let lastSection = "";

  return createPortal(
    <motion.div
      className="cmdk-backdrop"
      variants={backdrop}
      initial="hidden"
      animate="shown"
      exit="exit"
      onMouseDown={onClose}
    >
      <motion.div
        className="cmdk-dialog"
        role="dialog"
        aria-modal="true"
        aria-label={t("cmdk.title")}
        variants={dialog}
        onMouseDown={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          if (isImeComposing(e.nativeEvent)) return;
          if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            if (subMenu !== null) {
              setSubMenu(null);
              setRawInput("");
            } else {
              onClose();
            }
          }
        }}
      >
        <div className="cmdk-input-row">
          {subMenu !== null ? (
            <button
              type="button"
              className="cmdk-back-pill"
              onClick={() => {
                setSubMenu(null);
                setRawInput("");
              }}
              title={t("cmdk.back")}
            >
              <ArrowLeftIcon size={13} />
              <span>{subMenuTitle}</span>
            </button>
          ) : (
            <span className="cmdk-search-icon">
              {ftsLoading ? <Spinner size={15} /> : <SearchIcon size={15} />}
            </span>
          )}

          {subMenu === null && prefixMode !== "all" && (
            <span className="cmdk-mode-pill">
              {prefixMode === "actions"
                ? t("cmdk.modeActions")
                : prefixMode === "search"
                  ? t("cmdk.modeSearch")
                  : t("cmdk.modeWorkspaces")}
            </span>
          )}

          <input
            ref={inputRef}
            className="cmdk-input"
            type="text"
            role="combobox"
            aria-expanded="true"
            aria-controls="cmdk-listbox"
            aria-activedescendant={activeDomId}
            aria-autocomplete="list"
            aria-label={t("cmdk.title")}
            value={rawInput}
            placeholder={placeholder}
            onChange={(e) => setRawInput(e.target.value)}
            onKeyDown={handleKeyDown}
          />
        </div>

        <div id="cmdk-listbox" className="cmdk-list" role="listbox" aria-label={t("cmdk.title")}>
          {items.length === 0 ? (
            <div className="cmdk-empty">{emptyMessage}</div>
          ) : (
            items.map((item, idx) => {
              const showHeader = item.section !== lastSection;
              if (showHeader) lastSection = item.section;
              const isActive = idx === clampedIndex;
              return (
                <div key={item.id}>
                  {showHeader && (
                    <div className="cmdk-section" role="presentation">
                      {item.section}
                    </div>
                  )}
                  <button
                    ref={(el) => {
                      itemRefs.current[item.id] = el;
                    }}
                    id={`cmdk-opt-${item.id}`}
                    type="button"
                    role="option"
                    aria-selected={isActive}
                    className={`cmdk-item ${isActive ? "active" : ""}`}
                    onMouseEnter={() => setActiveIndex(idx)}
                    onClick={() => void item.onSelect()}
                  >
                    <span className={`cmdk-item-icon ${item.starred ? "starred" : ""}`}>{item.icon}</span>
                    <span className="cmdk-item-main">
                      <span className="cmdk-item-top">
                        <span className="cmdk-item-label">{item.label}</span>
                        {item.badge && <span className="cmdk-badge">{item.badge}</span>}
                      </span>
                      {item.snippet && item.searchQuery && (
                        <span className="cmdk-item-snippet">
                          <HighlightedSnippet text={item.snippet} query={item.searchQuery} />
                        </span>
                      )}
                      {!item.snippet && item.sublabel && <span className="cmdk-item-sub">{item.sublabel}</span>}
                    </span>
                    {item.meta && <span className="cmdk-item-meta">{item.meta}</span>}
                    {item.checked && (
                      <span className="cmdk-item-check">
                        <CheckIcon size={14} />
                      </span>
                    )}
                    {item.combo && <KeycapGroup combo={item.combo} />}
                    {item.hasSubmenu && (
                      <span className="cmdk-item-chevron">
                        <ChevronRightIcon size={14} />
                      </span>
                    )}
                  </button>
                </div>
              );
            })
          )}
        </div>

        <footer className="cmdk-footer">
          <span className="cmdk-hint">
            <kbd className="kbd-cap">↑</kbd>
            <kbd className="kbd-cap">↓</kbd>
            <span>{t("cmdk.hint.navigate")}</span>
          </span>
          <span className="cmdk-hint">
            <kbd className="kbd-cap">↵</kbd>
            <span>{t("cmdk.hint.select")}</span>
          </span>
          {subMenu !== null ? (
            <span className="cmdk-hint">
              <kbd className="kbd-cap">⌫</kbd>
              <span>{t("cmdk.hint.back")}</span>
            </span>
          ) : (
            <span className="cmdk-hint">
              <kbd className="kbd-cap">Tab</kbd>
              <kbd className="kbd-cap">&gt;</kbd>
              <kbd className="kbd-cap">/</kbd>
              <kbd className="kbd-cap">@</kbd>
              <span>{t("cmdk.hint.modes")}</span>
            </span>
          )}
          <span className="spacer" />
          <span className="cmdk-hint">
            <kbd className="kbd-cap">Esc</kbd>
            <span>{t("cmdk.hint.close")}</span>
          </span>
        </footer>
      </motion.div>
    </motion.div>,
    document.body,
  );
}
