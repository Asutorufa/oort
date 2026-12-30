import { useEffect, useRef } from "react";
import type { ContextMentionMeta, ContextProvider, ProjectRoot, SessionMentionCandidate, SessionMentionMode, WorkspaceFileEntry } from "../../api/types";
import { useT } from "../../i18n";
import { XIcon } from "../../brand/Icons";
import {
  estimatedTokensForMode,
  formatSessionMentionPath,
  nextSessionMentionMode,
  parseSessionMentionPath,
} from "./sessionMention";
import { contextProviderOf } from "./attachedContext";
import { ContextMentionChip } from "./ContextMentionChip";
import type { MentionCategoryTab } from "./useMentionSearch";

export { parseSessionMentionPath };

export function sessionModeLabel(t: ReturnType<typeof useT>, mode: SessionMentionMode): string {
  switch (mode) {
    case "last_turn":
      return t("composer.sessionModeLastTurn");
    case "recent_turns":
      return t("composer.sessionModeRecentTurns");
    case "summary":
    default:
      return t("composer.sessionModeSummary");
  }
}

export type { MentionCategoryTab };

export function MentionMenu({
  workspaceItems,
  docItems = [],
  mcpItems,
  sessionItems,
  contextItems = [],
  providers = [],
  ordered,
  selectedIndex,
  projectRoots,
  currentProjectId,
  showTabs,
  activeTab,
  onTabChange,
  onSelectIndex,
  onChoose,
}: {
  workspaceItems: WorkspaceFileEntry[];
  /** Project knowledge-base documents (`@doc:<filename>`, #109). */
  docItems?: WorkspaceFileEntry[];
  mcpItems: WorkspaceFileEntry[];
  sessionItems: WorkspaceFileEntry[];
  /** Items of plugin context providers (`@gh:pr/248`, #252). */
  contextItems?: WorkspaceFileEntry[];
  providers?: ContextProvider[];
  ordered: WorkspaceFileEntry[];
  selectedIndex: number;
  projectRoots?: ProjectRoot[];
  currentProjectId?: string | null;
  showTabs?: boolean;
  activeTab: MentionCategoryTab;
  onTabChange: (tab: MentionCategoryTab) => void;
  onSelectIndex: (index: number) => void;
  onChoose: (entry: WorkspaceFileEntry) => void;
}) {
  const t = useT();
  const box = useRef<HTMLDivElement>(null);
  // Keyboard selection keeps the chosen row in view.
  useEffect(() => {
    box.current?.querySelector(".mention-row.active")?.scrollIntoView({ block: "nearest" });
  }, [selectedIndex]);
  return (
    <div ref={box} className="slash-menu" role="listbox">
      {showTabs && (
        <div className="mention-tabs" role="tablist">
          {(["all", "files", "sessions"] as const).map((tab) => (
            <button
              key={tab}
              type="button"
              role="tab"
              aria-selected={activeTab === tab}
              className={`mention-tab ${activeTab === tab ? "active" : ""}`}
              onMouseDown={(e) => {
                e.preventDefault();
                onTabChange(tab);
              }}
            >
              <span>
                {tab === "all"
                  ? t("composer.mentionTabAll")
                  : tab === "files"
                    ? t("composer.mentionTabFiles")
                    : t("composer.mentionTabSessions")}
              </span>
              {tab === "sessions" && <kbd className="mention-tab-kbd">@s</kbd>}
            </button>
          ))}
          {providers.map((p) => {
            const tab = `ctx:${p.prefix}` as const;
            return (
              <button
                key={tab}
                type="button"
                role="tab"
                aria-selected={activeTab === tab}
                className={`mention-tab ${activeTab === tab ? "active" : ""}`}
                title={p.description || p.label}
                onMouseDown={(e) => {
                  e.preventDefault();
                  onTabChange(tab);
                }}
              >
                <span>
                  {p.icon && <span className="mention-ctx-icon">{p.icon}</span>}
                  {p.label}
                </span>
                <kbd className="mention-tab-kbd">@{p.prefix}:</kbd>
              </button>
            );
          })}
        </div>
      )}
      {workspaceItems.length > 0 && (
        <>
          <div className="slash-group slash-group-row">
            <span>
              {(projectRoots?.length ?? 0) > 1
                ? t("projects.mentionsMultiRoot")
                : t("composer.mentionFiles")}
            </span>
            {(projectRoots?.length ?? 0) > 1 && (
              <span className="sb-proj-roots">
                {t("projects.rootCount", { count: projectRoots!.length })}
              </span>
            )}
          </div>
          <ul>
            {workspaceItems.map((f) => {
              const i = ordered.indexOf(f);
              const rootMeta = f.root ? projectRoots?.find((r) => r.alias === f.root) : undefined;
              return (
                <li
                  key={f.path}
                  className={`mention-row ${i === selectedIndex ? "active" : ""}`}
                  onMouseEnter={() => onSelectIndex(i)}
                  onMouseDown={(e) => {
                    e.preventDefault();
                    onChoose(f);
                  }}
                >
                  <span className="slash-name">@{f.path}</span>
                  {rootMeta && (
                    <span className={`mention-root-tag ${rootMeta.is_primary ? "primary" : ""}`}>
                      {rootMeta.is_primary
                        ? t("projects.rootPrimary").toLowerCase()
                        : rootMeta.read_only
                          ? t("projects.rootReadOnly").toLowerCase()
                          : rootMeta.alias}
                    </span>
                  )}
                </li>
              );
            })}
          </ul>
        </>
      )}
      {docItems.length > 0 && (
        <>
          <div className={`slash-group slash-group-row ${workspaceItems.length > 0 ? "slash-group-sep" : ""}`}>
            <span>{t("composer.mentionDocs")}</span>
            <span className="sb-proj-roots">{t("composer.mentionDocsReady")}</span>
          </div>
          <ul>
            {docItems.map((f) => {
              const i = ordered.indexOf(f);
              return (
                <li
                  key={f.path}
                  className={`mention-row mention-doc ${i === selectedIndex ? "active" : ""}`}
                  title={f.description ?? undefined}
                  onMouseEnter={() => onSelectIndex(i)}
                  onMouseDown={(e) => {
                    e.preventDefault();
                    onChoose(f);
                  }}
                >
                  <div className="mention-row-main">
                    <span className="slash-name">@{f.path}</span>
                  </div>
                  {f.chunk_count != null && (
                    <div className="mention-row-badges">
                      <span className="mcp-badge-mime">{t("composer.docChunks", { count: f.chunk_count })}</span>
                    </div>
                  )}
                </li>
              );
            })}
          </ul>
        </>
      )}
      {mcpItems.length > 0 && (
        <>
          <div className={`slash-group ${workspaceItems.length > 0 || docItems.length > 0 ? "slash-group-sep" : ""}`}>
            {t("composer.mcpResources")}
          </div>
          <ul>
            {mcpItems.map((f) => {
              const i = ordered.indexOf(f);
              return (
                <li
                  key={f.path}
                  className={`mention-row ${i === selectedIndex ? "active" : ""}`}
                  onMouseEnter={() => onSelectIndex(i)}
                  onMouseDown={(e) => {
                    e.preventDefault();
                    onChoose(f);
                  }}
                >
                  <div className="mention-row-main">
                    <span className="slash-name">@{f.path}</span>
                  </div>
                  <div className="mention-row-badges">
                    {f.server && <span className="mcp-badge-server">{f.server}</span>}
                    {f.mime_type && <span className="mcp-badge-mime">{f.mime_type}</span>}
                  </div>
                </li>
              );
            })}
          </ul>
        </>
      )}
      {sessionItems.length > 0 && (
        <>
          <div className={`slash-group ${workspaceItems.length > 0 || docItems.length > 0 || mcpItems.length > 0 ? "slash-group-sep" : ""}`}>
            {t("composer.mentionSessions")}
          </div>
          <ul>
            {sessionItems.map((f) => {
              const i = ordered.indexOf(f);
              const cand = f.session;
              const sameProject = Boolean(currentProjectId && cand?.project_id === currentProjectId);
              const estTok = cand ? cand.estimated_tokens_summary : 0;
              return (
                <li
                  key={f.path}
                  className={`mention-row ${i === selectedIndex ? "active" : ""}`}
                  onMouseEnter={() => onSelectIndex(i)}
                  onMouseDown={(e) => {
                    e.preventDefault();
                    onChoose(f);
                  }}
                >
                  <div className="mention-row-main">
                    <span className="slash-name mention-session-title">@session: {cand?.title ?? f.description ?? f.path}</span>
                  </div>
                  <div className="mention-row-badges">
                    {sameProject && <span className="mcp-badge-server accent">{t("composer.sessionSameProject")}</span>}
                    {cand?.has_summary && <span className="mcp-badge-mime">{t("composer.sessionHasSummary")}</span>}
                    {estTok > 0 && <span className="mcp-badge-mime">{t("composer.sessionTokens", { count: estTok })}</span>}
                  </div>
                </li>
              );
            })}
          </ul>
        </>
      )}
      {contextItems.length > 0 && (
        <>
          <div className={`slash-group ${ordered.length > contextItems.length ? "slash-group-sep" : ""}`}>
            {contextItems[0].context?.label ?? contextItems[0].server}
          </div>
          <ul>
            {contextItems.map((f) => {
              const i = ordered.indexOf(f);
              const c = f.context;
              return (
                <li
                  key={f.path}
                  className={`mention-row mention-context ${i === selectedIndex ? "active" : ""}`}
                  title={c?.subtitle ?? f.path}
                  onMouseEnter={() => onSelectIndex(i)}
                  onMouseDown={(e) => {
                    e.preventDefault();
                    onChoose(f);
                  }}
                >
                  <div className="mention-row-main">
                    {c?.icon && <span className="mention-ctx-icon">{c.icon}</span>}
                    <span className="slash-name">{c?.title ?? f.description ?? f.path}</span>
                    <span className="mention-ctx-ref">@{f.path}</span>
                  </div>
                  <div className="mention-row-badges">
                    {c?.badge && <span className="mcp-badge-server">{c.badge}</span>}
                    {c?.token_estimate != null && c.token_estimate > 0 && (
                      <span className="mcp-badge-mime">{t("composer.sessionTokens", { count: c.token_estimate })}</span>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        </>
      )}
      <div className="slash-foot">
        <kbd>↑</kbd>
        <kbd>↓</kbd> {t("composer.navigate")} <kbd>Enter</kbd> {t("composer.choose")} <kbd>Esc</kbd> {t("composer.dismiss")}
      </div>
    </div>
  );
}

export function AttachedMentionPills({
  mentions,
  sessionMeta,
  sessionId,
  providers = [],
  contextMeta = {},
  onRemove,
  onCycleSessionMode,
  onOpenLibraryItem,
}: {
  mentions: string[];
  sessionMeta: Record<string, SessionMentionCandidate>;
  sessionId?: string;
  providers?: ContextProvider[];
  contextMeta?: Record<string, ContextMentionMeta>;
  onRemove: (path: string) => void;
  onCycleSessionMode: (oldPath: string, nextPath: string) => void;
  onOpenLibraryItem?: (id: string) => void;
}) {
  const t = useT();
  return (
    <>
      {mentions.map((path) => {
        const parsed = parseSessionMentionPath(path);
        if (parsed) {
          const cand = sessionMeta[parsed.sessionId];
          const title = cand?.title ?? parsed.sessionId.slice(0, 8);
          const modeText = sessionModeLabel(t, parsed.mode);
          const nextMode = nextSessionMentionMode(parsed.mode);
          const estTok = cand ? estimatedTokensForMode(cand, parsed.mode) : 0;
          return (
            <span key={`m:${path}`} className="attached-chip session-mention" title={`@session:${parsed.sessionId} (${modeText})`}>
              <span className="session-mention-label">@session: {title}</span>
              <button
                type="button"
                className="session-mention-mode-btn"
                title={t("composer.sessionSwitchMode", { mode: sessionModeLabel(t, nextMode) })}
                onClick={() => onCycleSessionMode(path, formatSessionMentionPath(parsed.sessionId, nextMode))}
              >
                {modeText}
              </button>
              {estTok > 0 && (
                <span className="session-mention-tok">{t("composer.sessionTokens", { count: estTok })}</span>
              )}
              <button aria-label={t("composer.removeChip", { name: title })} onClick={() => onRemove(path)}>
                <XIcon size={12} stroke={2} />
              </button>
            </span>
          );
        }
        const provider = contextProviderOf(path, providers);
        if (provider || contextMeta[path]) {
          return (
            <ContextMentionChip
              key={`m:${path}`}
              mention={path}
              sessionId={sessionId}
              provider={provider}
              meta={contextMeta[path]}
              onRemove={() => onRemove(path)}
            />
          );
        }
        const libId = path.startsWith("library:") ? path.slice("library:".length) : null;
        return (
          <span
            key={`m:${path}`}
            className={`attached-chip ${path.startsWith("mcp:") ? "mcp-resource" : path.startsWith("doc:") || libId ? "doc-mention" : ""}`}
            title={path}
          >
            {libId && onOpenLibraryItem ? (
              <button
                type="button"
                className="lib-mention-chip-btn"
                onClick={() => onOpenLibraryItem(libId)}
                title={t("lib.openInLibrary")}
              >
                @{path}
              </button>
            ) : (
              `@${path}`
            )}
            <button aria-label={t("composer.removeChip", { name: path })} onClick={() => onRemove(path)}>
              <XIcon size={12} stroke={2} />
            </button>
          </span>
        );
      })}
    </>
  );
}
