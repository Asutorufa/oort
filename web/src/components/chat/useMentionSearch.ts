import { useEffect, useMemo, useState } from "react";
import { sessions as sessionsApi } from "../../api";
import type { ContextMentionMeta, ContextProvider, SessionMentionCandidate, WorkspaceFileEntry } from "../../api/types";
import { contextProviderOf } from "./attachedContext";
import { isSessionOnlyMentionQuery, parseSessionMentionPath } from "./sessionMention";

/** `ctx:<prefix>` is the tab of a plugin context provider (#252). */
export type MentionCategoryTab = "all" | "files" | "sessions" | `ctx:${string}`;

/**
 * What the Composer's `@` picker lists for `mentionQuery`: workspace files, project documents,
 * MCP resources, past sessions, and the items of plugin context providers (`@gh:pr`).
 */
export function useMentionSearch({
  mentionQuery,
  sessionId,
  projectId,
  workspaceRoot,
  mentions,
}: {
  mentionQuery: string | null;
  sessionId?: string;
  projectId?: string | null;
  workspaceRoot?: string | null;
  mentions: string[];
}) {
  const [mentionFiles, setMentionFiles] = useState<WorkspaceFileEntry[]>([]);
  const [sessionMeta, setSessionMeta] = useState<Record<string, SessionMentionCandidate>>({});
  const [contextMeta, setContextMeta] = useState<Record<string, ContextMentionMeta>>({});
  const [providers, setProviders] = useState<ContextProvider[]>([]);
  const [mentionTab, setMentionTab] = useState<MentionCategoryTab>("all");
  const [mentionSel, setMentionSel] = useState(0);

  useEffect(() => {
    if (!sessionId) {
      setProviders([]);
      return;
    }
    let active = true;
    sessionsApi
      .contextProviders(sessionId)
      .then((list) => active && setProviders(list))
      .catch(() => active && setProviders([]));
    return () => {
      active = false;
    };
  }, [sessionId]);

  const typedProvider = mentionQuery !== null ? contextProviderOf(mentionQuery, providers) : undefined;
  const sessionOnlyQuery = mentionQuery !== null && isSessionOnlyMentionQuery(mentionQuery);
  const effectiveMentionTab: MentionCategoryTab = !sessionId || sessionOnlyQuery ? "sessions" : typedProvider ? `ctx:${typedProvider.prefix}` : mentionTab;
  const tabProvider = effectiveMentionTab.startsWith("ctx:") ? providers.find((p) => `ctx:${p.prefix}` === effectiveMentionTab) : undefined;

  useEffect(() => {
    if (mentionQuery === null) {
      setMentionFiles([]);
      setMentionTab("all");
      return;
    }
    let active = true;
    const attachedSessionIds = new Set(
      mentions.map((m) => parseSessionMentionPath(m)?.sessionId).filter((id): id is string => Boolean(id)),
    );
    const notAttached = (f: WorkspaceFileEntry) => {
      if (mentions.includes(f.path)) return false;
      const parsed = parseSessionMentionPath(f.path);
      return !(parsed && attachedSessionIds.has(parsed.sessionId));
    };
    // A provider's tab asks that provider, whether or not its prefix was typed.
    const query = tabProvider && !mentionQuery.startsWith(`${tabProvider.prefix}:`) ? `${tabProvider.prefix}:${mentionQuery}` : mentionQuery;
    const timer = window.setTimeout(() => {
      const fetchEntries =
        effectiveMentionTab === "sessions"
          ? sessionsApi
              .mentionCandidates(mentionQuery, { projectId, exclude: sessionId, limit: 12 })
              .then((cands): WorkspaceFileEntry[] =>
                cands.map((c) => ({
                  path: `session:${c.id}`,
                  size_bytes: 0,
                  kind: "session",
                  description: c.title,
                  session: c,
                })),
              )
          : sessionsApi.files(sessionId!, query, 20);
      fetchEntries
        .then((res) => {
          if (!active) return;
          const metaPatch: Record<string, SessionMentionCandidate> = {};
          for (const entry of res) {
            if (entry.session) metaPatch[entry.session.id] = entry.session;
          }
          if (Object.keys(metaPatch).length > 0) {
            setSessionMeta((prev) => ({ ...prev, ...metaPatch }));
          }
          setMentionFiles(res.filter(notAttached));
          setMentionSel(0);
        })
        .catch(() => {
          if (active) setMentionFiles([]);
        });
    }, 120);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [mentionQuery, effectiveMentionTab, tabProvider, sessionId, projectId, workspaceRoot, mentions]);

  const items = useMemo(() => {
    const onlySessions = effectiveMentionTab === "sessions";
    const onlyContext = effectiveMentionTab.startsWith("ctx:");
    const of = (kind: WorkspaceFileEntry["kind"]) => (onlySessions || onlyContext ? [] : mentionFiles.filter((f) => f.kind === kind));
    const files = onlySessions || onlyContext ? [] : mentionFiles.filter((f) => !f.kind || f.kind === "file");
    const workspace = effectiveMentionTab === "all" ? files.slice(0, 6) : files;
    const docs = [...of("project_doc"), ...of("library")];
    const mcp = of("mcp_resource");
    const sessions = effectiveMentionTab === "files" || onlyContext ? [] : mentionFiles.filter((f) => f.kind === "session");
    const context = mentionFiles.filter((f) => f.kind === "context");
    return { workspace, docs, mcp, sessions, context, ordered: [...workspace, ...docs, ...mcp, ...sessions, ...context] };
  }, [mentionFiles, effectiveMentionTab]);

  /** Keeps what the picker knew of a chosen entry, for its chip. */
  const remember = (entry: WorkspaceFileEntry) => {
    if (entry.session) setSessionMeta((prev) => ({ ...prev, [entry.session!.id]: entry.session! }));
    if (entry.context) setContextMeta((prev) => ({ ...prev, [entry.path]: entry.context! }));
    setMentionFiles([]);
    setMentionSel(0);
  };

  return {
    items,
    providers,
    sessionMeta,
    contextMeta,
    mentionTab,
    setMentionTab,
    effectiveMentionTab,
    mentionSel,
    setMentionSel,
    remember,
  };
}
