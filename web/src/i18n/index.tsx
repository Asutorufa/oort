import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { en, type Key as BaseKey, type Message } from "./en";
import { attachmentsEn, attachmentsJa, attachmentsKo, type AttachmentsKey } from "./attachments";
import { ja } from "./ja";
import { ko } from "./ko";
import { forkSearchEn, forkSearchJa, forkSearchKo, type ForkSearchKey } from "./forkSearch";
import { filesMentionsEn, filesMentionsJa, filesMentionsKo, type FilesMentionsKey } from "./filesMentions";
import { streamingToolsEn, streamingToolsJa, streamingToolsKo, type StreamingToolsKey } from "./streamingTools";
import { settingsLayoutEn, settingsLayoutJa, settingsLayoutKo, type SettingsLayoutKey } from "./settingsLayout";
import { workspaceObsEn, workspaceObsJa, workspaceObsKo, type WorkspaceObsKey } from "./workspaceObs";
import { commandPaletteEn, commandPaletteJa, commandPaletteKo, type CommandPaletteKey } from "./commandPalette";
import { contextBreakdownEn, contextBreakdownJa, contextBreakdownKo, type ContextBreakdownKey } from "./contextBreakdown";
import { quotingEn, quotingJa, quotingKo, type QuotingKey } from "./quoting";
import { widgetsEn, widgetsJa, widgetsKo, type WidgetsKey } from "./widgets";
import { notificationsEn, notificationsJa, notificationsKo, type NotificationsKey } from "./notifications";
import { sessionActionsEn, sessionActionsJa, sessionActionsKo, type SessionActionsKey } from "./sessionActions";
import { approvalRulesEn, approvalRulesJa, approvalRulesKo, type ApprovalRulesKey } from "./approvalRules";
import { canvasEn, canvasJa, canvasKo, type CanvasKey } from "./canvas";
import { responsiveEn, responsiveJa, responsiveKo, type ResponsiveKey } from "./responsive";
import { voiceEn, voiceJa, voiceKo, type VoiceKey } from "./voice";
import { mcpCapabilitiesEn, mcpCapabilitiesJa, mcpCapabilitiesKo, type McpCapabilitiesKey } from "./mcpCapabilities";
import { mcpExtensionsEn, mcpExtensionsJa, mcpExtensionsKo, type McpExtensionsKey } from "./mcpExtensions";
import { historyBranchesEn, historyBranchesJa, historyBranchesKo, type HistoryBranchesKey } from "./historyBranches";
import { projectsEn, projectsJa, projectsKo, type ProjectsKey } from "./projects";
import { sandboxEn, sandboxJa, sandboxKo, type SandboxKey } from "./sandbox";
import { remoteNodesEn, remoteNodesJa, remoteNodesKo, type RemoteNodesKey } from "./remoteNodes";
import { sshEn, sshJa, sshKo, type SshKey } from "./ssh";
import { acpEn, acpJa, acpKo, type AcpKey } from "./acp";
import { acpPhase3En, acpPhase3Ja, acpPhase3Ko, type AcpPhase3Key } from "./acpPhase3";
import { sessionGoalEn, sessionGoalJa, sessionGoalKo, type SessionGoalKey } from "./sessionGoal";
import { subagentTimelineEn, subagentTimelineJa, subagentTimelineKo, type SubagentTimelineKey } from "./subagentTimeline";
import { terminalEn, terminalJa, terminalKo, type TerminalKey } from "./terminal";
import { worktreesEn, worktreesJa, worktreesKo, type WorktreesKey } from "./worktrees";
import { desktopEn, desktopJa, desktopKo, type DesktopKey } from "./desktop";
import { backupEn, backupJa, backupKo, type BackupKey } from "./backup";
import { skillHistoryEn, skillHistoryJa, skillHistoryKo, type SkillHistoryKey } from "./skillHistory";
import { projectKnowledgeEn, projectKnowledgeJa, projectKnowledgeKo, type ProjectKnowledgeKey } from "./projectKnowledge";
import { stickersEn, stickersJa, stickersKo, type StickersKey } from "./stickers";
import { notificationCenterEn, notificationCenterJa, notificationCenterKo, type NotificationCenterKey } from "./notificationCenter";
import { waitingStatusEn, waitingStatusJa, waitingStatusKo, type WaitingStatusKey } from "./waitingStatus";
import { workspaceCodeEn, workspaceCodeJa, workspaceCodeKo, type WorkspaceCodeKey } from "./workspaceCode";
import { workspaceWorkbenchEn, workspaceWorkbenchJa, workspaceWorkbenchKo, type WorkspaceWorkbenchKey } from "./workspaceWorkbench";
import { missionControlEn, missionControlJa, missionControlKo, type MissionControlKey } from "./missionControl";
import { planModeEn, planModeJa, planModeKo, type PlanModeKey } from "./planMode";
import { handoffEn, handoffJa, handoffKo, type HandoffKey } from "./handoff";
import { automationEn, automationJa, automationKo, type AutomationKey } from "./automation";
import { everydayEn, everydayJa, everydayKo, type EverydayKey } from "./everyday";
import { avatarPackEn, avatarPackJa, avatarPackKo, type AvatarPackKey } from "./avatarPack";
import { botsEn, botsJa, botsKo, type BotsKey } from "./bots";
import { memoryNotebookEn, memoryNotebookJa, memoryNotebookKo, type MemoryNotebookKey } from "./memoryNotebook";
import { libraryEn, libraryJa, libraryKo, type LibraryKey } from "./library";
import { modelCatalogEn, modelCatalogJa, modelCatalogKo, type ModelCatalogKey } from "./modelCatalog";
import { providerTuningEn, providerTuningJa, providerTuningKo, type ProviderTuningKey } from "./providerTuning";
import { webSearchEn, webSearchJa, webSearchKo, type WebSearchKey } from "./webSearch";
import { refreshPrefixEn, refreshPrefixJa, refreshPrefixKo, type RefreshPrefixKey } from "./refreshPrefix";
import { connectorSetupEn, connectorSetupJa, connectorSetupKo, type ConnectorSetupKey } from "./connectorSetup";
import { composerDockEn, composerDockJa, composerDockKo, type ComposerDockKey } from "./composerDock";
import { privateChatEn, privateChatJa, privateChatKo, type PrivateChatKey } from "./privateChat";
import { shareEn, shareJa, shareKo, type ShareKey } from "./share";
import { chatSceneEn, chatSceneJa, chatSceneKo, type ChatSceneKey } from "./chatScene";
import { outreachEn, outreachJa, outreachKo, type OutreachKey } from "./outreach";

/**
 * Lightweight, type-safe i18n.
 *
 * - `en` is the source of truth; `ja` and `ko` are typed as `Dict`, so a missing, extra or
 *   misspelled key fails `tsc`.
 * - Messages interpolate `{{name}}`; a message may be `{ one, other }` and is chosen with
 *   `Intl.PluralRules` from the `count` parameter (Japanese and Korean only need `other`).
 * - Only the UI changes language: prompts, history and anything sent to the model are untouched.
 */

export type Locale = "en" | "ja" | "ko";
export const LOCALES: { id: Locale; code: string; native: string }[] = [
  { id: "en", code: "EN", native: "English" },
  { id: "ja", code: "JA", native: "日本語" },
  { id: "ko", code: "KO", native: "한국어" },
];

export type Key =
  | BaseKey
  | OutreachKey
  | ChatSceneKey
  | ShareKey
  | ProjectKnowledgeKey
  | ForkSearchKey
  | FilesMentionsKey
  | StreamingToolsKey
  | SettingsLayoutKey
  | WorkspaceObsKey
  | CommandPaletteKey
  | QuotingKey
  | ContextBreakdownKey
  | WidgetsKey
  | NotificationsKey
  | SessionActionsKey
  | AttachmentsKey
  | ApprovalRulesKey
  | CanvasKey
  | ResponsiveKey
  | VoiceKey
  | McpCapabilitiesKey
  | McpExtensionsKey
  | HistoryBranchesKey
  | ProjectsKey
  | SandboxKey
  | SshKey
  | RemoteNodesKey
  | TerminalKey
  | WorktreesKey
  | AcpKey
  | AcpPhase3Key
  | SessionGoalKey
  | SubagentTimelineKey
  | WaitingStatusKey
  | DesktopKey
  | BackupKey | SkillHistoryKey
  | StickersKey
  | NotificationCenterKey
  | WorkspaceWorkbenchKey
  | WorkspaceCodeKey
  | MissionControlKey
  | PlanModeKey
  | HandoffKey
  | AutomationKey
  | EverydayKey
  | BotsKey | AvatarPackKey
  | MemoryNotebookKey
  | LibraryKey
  | ProviderTuningKey | ModelCatalogKey
  | WebSearchKey
  | RefreshPrefixKey
  | ConnectorSetupKey
  | PrivateChatKey
  | ComposerDockKey;
const DICTS: Record<Locale, Record<Key, Message>> = {
  en: { ...en, ...forkSearchEn, ...filesMentionsEn, ...streamingToolsEn, ...settingsLayoutEn, ...workspaceObsEn, ...commandPaletteEn, ...quotingEn, ...contextBreakdownEn, ...widgetsEn, ...notificationsEn, ...sessionActionsEn, ...attachmentsEn, ...approvalRulesEn, ...canvasEn, ...responsiveEn, ...voiceEn, ...mcpCapabilitiesEn, ...mcpExtensionsEn, ...historyBranchesEn, ...projectsEn, ...sandboxEn, ...sshEn, ...remoteNodesEn, ...terminalEn, ...worktreesEn, ...acpEn, ...acpPhase3En, ...sessionGoalEn, ...subagentTimelineEn, ...waitingStatusEn, ...desktopEn, ...backupEn, ...stickersEn, ...workspaceWorkbenchEn, ...workspaceCodeEn, ...missionControlEn, ...planModeEn, ...handoffEn, ...automationEn, ...notificationCenterEn, ...projectKnowledgeEn, ...everydayEn, ...botsEn, ...avatarPackEn, ...memoryNotebookEn, ...libraryEn, ...providerTuningEn, ...modelCatalogEn, ...webSearchEn, ...connectorSetupEn, ...refreshPrefixEn, ...skillHistoryEn, ...privateChatEn, ...composerDockEn, ...outreachEn, ...shareEn, ...chatSceneEn },
  ja: { ...ja, ...forkSearchJa, ...filesMentionsJa, ...streamingToolsJa, ...settingsLayoutJa, ...workspaceObsJa, ...commandPaletteJa, ...quotingJa, ...contextBreakdownJa, ...widgetsJa, ...notificationsJa, ...sessionActionsJa, ...attachmentsJa, ...approvalRulesJa, ...canvasJa, ...responsiveJa, ...voiceJa, ...mcpCapabilitiesJa, ...mcpExtensionsJa, ...historyBranchesJa, ...projectsJa, ...sandboxJa, ...sshJa, ...remoteNodesJa, ...terminalJa, ...worktreesJa, ...acpJa, ...acpPhase3Ja, ...sessionGoalJa, ...subagentTimelineJa, ...waitingStatusJa, ...desktopJa, ...backupJa, ...stickersJa, ...workspaceWorkbenchJa, ...workspaceCodeJa, ...missionControlJa, ...planModeJa, ...handoffJa, ...automationJa, ...notificationCenterJa, ...projectKnowledgeJa, ...everydayJa, ...botsJa, ...avatarPackJa, ...memoryNotebookJa, ...libraryJa, ...providerTuningJa, ...modelCatalogJa, ...webSearchJa, ...connectorSetupJa, ...refreshPrefixJa, ...skillHistoryJa, ...privateChatJa, ...composerDockJa, ...outreachJa, ...shareJa, ...chatSceneJa },
  ko: { ...ko, ...forkSearchKo, ...filesMentionsKo, ...streamingToolsKo, ...settingsLayoutKo, ...workspaceObsKo, ...commandPaletteKo, ...quotingKo, ...contextBreakdownKo, ...widgetsKo, ...notificationsKo, ...sessionActionsKo, ...attachmentsKo, ...approvalRulesKo, ...canvasKo, ...responsiveKo, ...voiceKo, ...mcpCapabilitiesKo, ...mcpExtensionsKo, ...historyBranchesKo, ...projectsKo, ...sandboxKo, ...sshKo, ...remoteNodesKo, ...terminalKo, ...worktreesKo, ...acpKo, ...acpPhase3Ko, ...sessionGoalKo, ...subagentTimelineKo, ...waitingStatusKo, ...desktopKo, ...backupKo, ...stickersKo, ...workspaceWorkbenchKo, ...workspaceCodeKo, ...missionControlKo, ...planModeKo, ...handoffKo, ...automationKo, ...notificationCenterKo, ...projectKnowledgeKo, ...everydayKo, ...botsKo, ...avatarPackKo, ...memoryNotebookKo, ...libraryKo, ...providerTuningKo, ...modelCatalogKo, ...webSearchKo, ...connectorSetupKo, ...refreshPrefixKo, ...skillHistoryKo, ...privateChatKo, ...composerDockKo, ...outreachKo, ...shareKo, ...chatSceneKo },
};

/** The active locale, for the few places outside React state (kept in sync by the provider). */
let active: Locale = "en";
export const currentLocale = () => active;
const KEY = "oort.locale";

export type Params = Record<string, string | number>;
export type T = (key: Key, params?: Params) => string;

function detect(): Locale {
  const saved = localStorage.getItem(KEY);
  if (saved === "en" || saved === "ja" || saved === "ko") return saved;
  for (const l of navigator.languages ?? [navigator.language]) {
    const base = l.toLowerCase().split("-")[0];
    if (base === "ja" || base === "ko" || base === "en") return base;
  }
  return "en";
}

function render(locale: Locale, msg: Message, params?: Params): string {
  let text: string;
  if (typeof msg === "string") text = msg;
  else {
    const n = Number(params?.count ?? 0);
    const cat = new Intl.PluralRules(locale).select(n) as keyof typeof msg;
    text = (msg[cat] ?? msg.other) as string;
  }
  if (!params) return text;
  return text.replace(/\{\{(\w+)\}\}/g, (m, k: string) => (k in params ? String(params[k]) : m));
}

export function translate(locale: Locale, key: Key, params?: Params): string {
  return render(locale, DICTS[locale][key] ?? DICTS.en[key], params);
}

interface I18n {
  locale: Locale;
  setLocale: (l: Locale) => void;
  t: T;
  /** Locale-aware formatting. */
  fmt: {
    number: (n: number, opts?: Intl.NumberFormatOptions) => string;
    compact: (n: number) => string;
    percent: (ratio: number, digits?: number) => string;
    date: (ms: number, opts?: Intl.DateTimeFormatOptions) => string;
    time: (ms: number) => string;
    relative: (ms: number) => string;
    ms: (ms: number | null | undefined) => string;
  };
}

const Ctx = createContext<I18n | null>(null);

export function I18nProvider({ children }: { children: ReactNode }) {
  const [locale, setLocaleState] = useState<Locale>(detect);
  active = locale;
  useEffect(() => {
    document.documentElement.lang = locale;
  }, [locale]);
  const setLocale = useCallback((l: Locale) => {
    localStorage.setItem(KEY, l);
    setLocaleState(l);
  }, []);
  const value = useMemo<I18n>(() => {
    const nf = new Intl.NumberFormat(locale);
    const rtf = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
    const t: T = (key, params) => translate(locale, key, params);
    return {
      locale,
      setLocale,
      t,
      fmt: {
        number: (n, opts) => (opts ? new Intl.NumberFormat(locale, opts).format(n) : nf.format(n)),
        compact: (n) => new Intl.NumberFormat(locale, { notation: "compact", maximumFractionDigits: 1 }).format(n),
        percent: (r, digits = 1) => new Intl.NumberFormat(locale, { style: "percent", maximumFractionDigits: digits }).format(r),
        date: (ms, opts) => new Intl.DateTimeFormat(locale, opts ?? { dateStyle: "medium", timeStyle: "short" }).format(ms),
        time: (ms) => new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit", second: "2-digit" }).format(ms),
        relative: (ms) => {
          const s = Math.round((ms - Date.now()) / 1000);
          const a = Math.abs(s);
          if (a < 60) return rtf.format(s, "second");
          if (a < 3600) return rtf.format(Math.round(s / 60), "minute");
          if (a < 86400) return rtf.format(Math.round(s / 3600), "hour");
          return rtf.format(Math.round(s / 86400), "day");
        },
        ms: (ms) => {
          if (ms == null) return "–";
          if (ms < 1000) return `${nf.format(Math.round(ms))} ms`;
          return `${new Intl.NumberFormat(locale, { maximumFractionDigits: ms < 10_000 ? 2 : 1 }).format(ms / 1000)} s`;
        },
      },
    };
  }, [locale, setLocale]);
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useI18n(): I18n {
  const v = useContext(Ctx);
  if (!v) throw new Error("useI18n outside I18nProvider");
  return v;
}

/** Shorthand for components that only translate. */
export const useT = (): T => useI18n().t;
