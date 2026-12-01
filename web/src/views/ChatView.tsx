import { animate, AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { fadeSlow, unfold } from "../lib/motion";
import { useT, type Key, type T } from "../i18n";
import { commands as commandsApi, errorText, sessions } from "../api";
import type { ActiveSessionHandle } from "../components/common/CommandPalette";
import { useToast } from "../components/common/Toast";
import type { ApprovalPolicy, InputRequest, ReasoningEffort, ServerToolConfig, SessionSummary, ToolResult, TurnUsage } from "../api/types";
import { supportsWebSearch } from "../api/vendorCatalog";
import { Composer } from "../components/chat/Composer";
import { Inspector } from "../components/chat/Inspector";
import { lastPlan, PlanPill } from "../components/chat/PlanTracker";
import { BgTasksPill } from "../components/chat/BgTasksPill";
import { WorkspaceChangesPill } from "../components/chat/WorkspaceChangesPill";
import { ScrollToBottom } from "../components/chat/ScrollToBottom";
import { Thread, type ThreadHandle } from "../components/chat/Thread";
import { SessionTurnInspector } from "../components/chat/TurnInspector";
import { Welcome } from "../components/chat/Welcome";
import { SelectionBar, SelectionPopover, type SelectionHandlers } from "../components/chat/SelectionActions";
import { SideAskCard } from "../components/chat/SideAskCard";
import { useMediaQuery, useQuoteSelection } from "../hooks/useQuoteSelection";
import { MAX_QUOTES, newQuote, withQuotes } from "../lib/quote";
import type { Selected } from "../lib/selectionMarkdown";
import { Empty, ErrorBar } from "../components/common";
import { navigate } from "../hooks/useHashRoute";
import { useOnReturn } from "../hooks/useOnReturn";
import { useResource } from "../hooks/useResource";
import { useSessionStream } from "../hooks/useSessionStream";
import { clearModelLists, modelList } from "../lib/modelList";
import { deleteDraft, updateDraft, useDraft } from "../lib/drafts";
import { formatResponse, type WidgetActions } from "../widgets/protocol";
import { parsePartialJson } from "../widgets/partialJson";
import { CanvasPane } from "../components/canvas/CanvasPane";
import { CanvasOpenContext, type OpenCodeCanvasArgs } from "../components/canvas/context";
import { deriveCanvases, inferCanvasKindFromPath, type AdhocCanvas } from "../components/canvas/model";

/** Command results arrive in English from the server; shown in the UI language. */
const COMMAND_MESSAGES: Record<string, Key> = {
  "Compaction requested": "cmd.compacted",
  "Approval: run every tool automatically": "cmd.policyAll",
  "Approval: read-only tools run automatically": "cmd.policyReadonly",
  "Approval: ask every time": "cmd.policyAsk",
  Stopped: "cmd.stopped",
  "Nothing was running": "cmd.nothingRunning",
  "Export ready": "cmd.exportReady",
  "New chat started": "cmd.newChat",
};
const commandMessage = (t: T, m: string) => {
  const k = COMMAND_MESSAGES[m.replace(/^✓\s*/, "")];
  return k ? t(k) : m;
};
const commandError = (t: T, m: string) =>
  m.startsWith("/approval takes") ? t("cmd.approvalArgs") : /needs an open conversation/.test(m) ? t("cmd.needsChat") : m;

const NO_SESSIONS: SessionSummary[] = [];

const STATUS: Record<string, Key | null> = { running: null, needs_approval: "status.needsApproval", halted: "status.halted", idle: null };

export function ChatView({
  selected,
  visible,
  onListChanged,
  onSessionHandle,
}: {
  selected: string | null;
  /** False while settings cover the chat; turning true again reloads what settings may have changed. */
  visible: boolean;
  onListChanged: () => void;
  onSessionHandle?: (handle: ActiveSessionHandle | null) => void;
}) {
  useEffect(() => {
    if (!selected || selected === "new") {
      onSessionHandle?.(null);
    }
  }, [selected, onSessionHandle]);

  if (!selected || selected === "new") {
    return (
      <Welcome
        visible={visible}
        onCreated={(id) => {
          onListChanged();
          navigate("chat", id);
        }}
      />
    );
  }
  return <Session key={selected} id={selected} visible={visible} onListChanged={onListChanged} onSessionHandle={onSessionHandle} />;
}

function Session({
  id,
  visible,
  onListChanged,
  onSessionHandle,
}: {
  id: string;
  visible: boolean;
  onListChanged: () => void;
  onSessionHandle?: (handle: ActiveSessionHandle | null) => void;
}) {
  const { detail, live, log, conn, error: loadError, refresh, loadOlder, toolTimes, subagents, plan } = useSessionStream(
    id,
    () => {
      deleteDraft(id);
      onListChanged();
      navigate("chat");
    },
    (outcome) => toast(t(outcome === "done" ? "ctx.compactDone" : "ctx.compactSkipped")),
  );
  const commandList = useResource(commandsApi.list);
  const childList = useResource(() => sessions.children(id));
  const [models, setModels] = useState<string[] | "failed">([]);
  const toast = useToast();
  const t = useT();
  const reduced = useReducedMotion();
  const [trace, setTrace] = useState<string | null>(null);
  // Children appear as subagents start; refresh their list when one is new.
  const knownChildren = Object.values(subagents).map((s) => s.subSessionId).join(",");
  const reloadChildren = childList.reload;
  useEffect(() => {
    reloadChildren();
  }, [knownChildren, detail?.history.total_count, reloadChildren]);
  const [error, setError] = useState<string | null>(null);
  // Pick up the automatic retry when it fires (its events start a new loop on the server).
  const retryAt = detail?.last_error?.retry_at ?? null;
  useEffect(() => {
    if (retryAt == null) return;
    const timer = window.setTimeout(refresh, Math.max(0, retryAt - Date.now()) + 800);
    return () => window.clearTimeout(timer);
  }, [retryAt, refresh]);
  // Models of this chat's provider, for switching (cached per provider for the page's life).
  const providerId = detail?.settings.provider_id ?? null;
  useEffect(() => {
    if (!providerId) return;
    let active = true;
    modelList(providerId)
      .then((m) => active && setModels(m))
      .catch(() => active && setModels("failed"));
    return () => {
      active = false;
    };
  }, [providerId]);
  const reloadCommands = commandList.reload;
  useOnReturn(visible, () => {
    reloadCommands();
    refresh();
    clearModelLists();
    if (providerId) modelList(providerId).then(setModels, () => setModels("failed"));
  });
  const [inspector, setInspector] = useState(false);
  const [changesOpen, setChangesOpen] = useState(false);
  const [canvasOpen, setCanvasOpen] = useState(false);
  const [activeCanvasId, setActiveCanvasId] = useState<string | null>(null);
  const [activeCanvasVersion, setActiveCanvasVersion] = useState<number | null>(null);
  const [adhocCanvas, setAdhocCanvas] = useState<AdhocCanvas | null>(null);
  const [canvasWidthPct, setCanvasWidthPct] = useState(50);
  const [resizingCanvas, setResizingCanvas] = useState(false);
  const chatRootRef = useRef<HTMLDivElement>(null);
  const [bgTasksOpen, setBgTasksOpen] = useState(false);
  const bgTaskCountRef = useRef(0);
  const [inspect, setInspect] = useState<TurnUsage | null>(null);
  const [title, setTitle] = useState<string | null>(null);
  // A new title (generated or renamed) fades into the header and reaches the sidebar at once.
  const titleRef = useRef<HTMLInputElement>(null);
  const shownTitle = useRef<string | undefined>(undefined);
  const savedTitle = detail?.title;
  useEffect(() => {
    if (savedTitle === undefined) return;
    if (shownTitle.current !== undefined && shownTitle.current !== savedTitle) {
      if (titleRef.current) animate(titleRef.current, { opacity: [0.2, 1] }, fadeSlow);
      onListChanged();
    }
    shownTitle.current = savedTitle;
  }, [savedTitle, onListChanged]);

  const send = useCallback(
    async (input: InputRequest) => {
      // The composer holds its draft itself; this covers widgets and selection actions.
      if (live.compacting && (input.type === "steer" || input.type === "interrupt")) {
        toast(t("ctx.compactingPlaceholder"), "error");
        throw new Error("compacting");
      }
      try {
        await sessions.input(id, input);
        setError(null);
      } catch (e) {
        setError(errorText(e));
        throw e;
      }
    },
    [id, live.compacting, toast, t],
  );
  const actions: WidgetActions = useMemo(
    () => ({
      respond: (callId, type, payload) => send({ type: "steer", text: formatResponse(callId, type, payload) }),
      prompt: (text) => send({ type: "steer", text }),
      compact: () => send({ type: "compact" }),
      approve: (callId) => send({ type: "approval", call_id: callId, decision: "approve" }),
      deny: (callId, reason) => send({ type: "approval", call_id: callId, decision: "deny", reason }),
    }),
    [send],
  );
  /** Returns whether the change was saved (errors are shown in the bar). */
  const patch = useCallback(
    async (req: {
      title?: string;
      approval_policy?: ApprovalPolicy;
      reasoning_effort?: ReasoningEffort;
      model?: string;
      enabled_server_tools?: ServerToolConfig;
    }) => {
      try {
        await sessions.patch(id, req);
        refresh();
        onListChanged();
        return true;
      } catch (e) {
        setError(errorText(e));
        return false;
      }
    },
    [id, refresh, onListChanged],
  );


  const toolResults = useMemo(() => {
    const m = new Map<string, ToolResult>();
    for (const msg of detail?.raw ?? []) {
      for (const p of msg.content) {
        if (p.kind === "tool_result") m.set(p.tool_call_id, p);
      }
    }
    return m;
  }, [detail?.raw]);

  const canvases = useMemo(
    () => (detail ? deriveCanvases(detail.raw, live.steps, toolResults, parsePartialJson) : []),
    [detail, live.steps, toolResults],
  );

  // Auto-open the Canvas pane when a new render_canvas call starts streaming.
  const seenStreamingCallRef = useRef<string | null>(null);
  useEffect(() => {
    for (const doc of canvases) {
      const latest = doc.versions[doc.versions.length - 1];
      if (latest?.streaming && seenStreamingCallRef.current !== latest.callId) {
        seenStreamingCallRef.current = latest.callId;
        setAdhocCanvas(null);
        setActiveCanvasId(doc.id);
        setActiveCanvasVersion(null);
        setInspector(false);
        setChangesOpen(false);
        setCanvasOpen(true);
        break;
      }
    }
  }, [canvases]);

  const openCanvasDoc = useCallback((docId: string, version?: number) => {
    setAdhocCanvas(null);
    setActiveCanvasId(docId);
    setActiveCanvasVersion(version ?? null);
    setInspector(false);
    setChangesOpen(false);
    setCanvasOpen(true);
  }, []);

  const openCodeInCanvas = useCallback(
    ({ kind, content, title: customTitle }: OpenCodeCanvasArgs) => {
      setAdhocCanvas({
        source: "codeblock",
        id: `snippet-${kind}`,
        title: customTitle ?? `${kind.toUpperCase()} preview`,
        kind,
        content,
      });
      setInspector(false);
      setChangesOpen(false);
      setCanvasOpen(true);
    },
    [],
  );

  const openWorkspaceFileInCanvas = useCallback(
    async (filePath: string) => {
      const kind = inferCanvasKindFromPath(filePath);
      if (!kind) return;
      try {
        const res = await sessions.readWorkspaceFile(id, filePath);
        const name = filePath.split("/").pop() || filePath;
        setAdhocCanvas({
          source: "workspace",
          id: name.replace(/\.[^.]+$/, "") || "workspace-file",
          title: filePath,
          kind,
          content: res.content,
          path: filePath,
        });
        setInspector(false);
        setChangesOpen(false);
        setCanvasOpen(true);
      } catch (e) {
        toast(errorText(e), "error");
      }
    },
    [id, toast],
  );

  const openInspector = useCallback((next: boolean) => {
    setInspector(next);
    if (next) {
      setCanvasOpen(false);
      setChangesOpen(false);
    }
  }, []);

  const openChanges = useCallback((next: boolean) => {
    setChangesOpen(next);
    if (next) {
      setCanvasOpen(false);
      setInspector(false);
    }
  }, []);

  const startCanvasResize = useCallback((e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const root = chatRootRef.current;
    if (!root) return;
    setResizingCanvas(true);
    const onMove = (ev: PointerEvent) => {
      const rect = root.getBoundingClientRect();
      if (rect.width <= 0) return;
      const pct = ((rect.right - ev.clientX) / rect.width) * 100;
      setCanvasWidthPct(Math.max(30, Math.min(72, Math.round(pct * 10) / 10)));
    };
    const onUp = () => {
      setResizingCanvas(false);
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  }, []);

  const handleBgTaskCount = useCallback((count: number) => {
    bgTaskCountRef.current = count;
  }, []);

  // Selection quoting. The queued quotes are part of this chat's draft.
  const main = useRef<HTMLDivElement>(null);
  const touch = useMediaQuery("(pointer: coarse)");
  const { selected, clear: clearSelection } = useQuoteSelection(main, visible && !!detail, touch);
  const { quotes } = useDraft(id);
  const [focusSignal, setFocusSignal] = useState(0);
  const thread = useRef<ThreadHandle>(null);
  const [away, setAway] = useState(false);
  const [side, setSide] = useState<{ key: number; selected: Selected } | null>(null);
  const closeSide = useCallback(() => setSide(null), []);
  useEffect(() => {
    if (!visible) setSide(null);
  }, [visible]);

  const addQuote = (text: string) => {
    if (quotes.length >= MAX_QUOTES) return toast(t("quote.limit", { max: MAX_QUOTES }), "error");
    updateDraft(id, (d) => ({ quotes: [...d.quotes, newQuote(text)] }));
    // After the button press that got here has finished.
    requestAnimationFrame(() => setFocusSignal((n) => n + 1));
  };
  const takesInput = !!detail && detail.status !== "halted";
  const selectionHandlers: SelectionHandlers = {
    onQuote: takesInput
      ? (s) => {
          addQuote(s.text);
          clearSelection();
        }
      : undefined,
    // While the agent works this is a steer, like anything else sent then.
    onExplain: takesInput
      ? (s) => {
          clearSelection();
          void send({ type: "steer", text: withQuotes([s], t("quote.explainPrompt")) }).catch(() => {});
        }
      : undefined,
    onSideAsk: (s) => {
      clearSelection();
      setSide((cur) => ({ key: (cur?.key ?? 0) + 1, selected: s }));
    },
  };

  const hasWorkspace = !!detail?.lineage.workspace_root;
  const failed = !!detail?.last_error;
  const busy = detail?.status === "running" && !failed;
  const currentModel = detail?.model ?? "";

  // Expose active session controls to the global command palette and shortcut handler.
  useEffect(() => {
    if (!onSessionHandle) return;
    if (!detail) {
      onSessionHandle(null);
      return;
    }
    onSessionHandle({
      sessionId: id,
      providerId,
      currentModel,
      busy,
      hasWorkspace,
      inspectorOpen: inspector,
      changesOpen,
      bgTasksOpen,
      toggleInspector: () => openInspector(!inspector),
      toggleChanges: () => {
        if (hasWorkspace) openChanges(!changesOpen);
      },
      toggleBgTasks: () => {
        if (!hasWorkspace || bgTaskCountRef.current === 0) {
          toast(t("cmdk.noBgTasks"));
          return;
        }
        setBgTasksOpen((v) => !v);
      },
      compact: () => {
        void send({ type: "compact" }).catch(() => {});
      },
      stop: () => {
        void sessions.cancel(id).catch((e) => setError(errorText(e)));
      },
      switchModel: async (m: string) => {
        if (await patch({ model: m })) toast(t("composer.modelSwitched", { model: m }));
      },
    });
  }, [onSessionHandle, detail, id, providerId, currentModel, busy, hasWorkspace, inspector, changesOpen, bgTasksOpen, openInspector, openChanges, send, patch, toast, t]);

  useEffect(() => {
    return () => {
      onSessionHandle?.(null);
    };
  }, [onSessionHandle]);

  const runCommand = async (name: string, args: string) => {
    try {
      const r = await commandsApi.run(name, id, args);
      toast(commandMessage(t, r.message));
      if (r.effect.download) window.location.href = r.effect.download;
      if (r.effect.navigate_session) {
        onListChanged();
        navigate("chat", r.effect.navigate_session);
      }
      refresh();
    } catch (e) {
      toast(commandError(t, errorText(e)), "error");
      throw e;
    }
  };

  /** A new chat like this one, starting from what a side ask explained. */
  const continueSideAsk = async (selection: string, answer: string) => {
    if (!detail) return;
    try {
      const d = await sessions.create({
        provider_id: detail.settings.provider_id,
        model: detail.model,
        mcp_server_ids: detail.settings.mcp_servers.map((b) => b.id),
        builtin_groups: detail.lineage.builtin_groups,
        workspace_root: detail.lineage.workspace_root ?? undefined,
        approval_policy: detail.approval_policy,
        message: withQuotes([newQuote(selection), newQuote(answer)], t("side.followUp")),
      });
      setSide(null);
      onListChanged();
      navigate("chat", d.id);
    } catch (e) {
      setSide(null);
      setError(errorText(e));
    }
  };

  /** A new chat like this one, plus the MCP server just registered. */
  const startWithMcp = async (serverId: string) => {
    if (!detail) return;
    try {
      const d = await sessions.create({
        provider_id: detail.settings.provider_id,
        model: detail.settings.model,
        mcp_server_ids: [...detail.settings.mcp_servers.map((b) => b.id), serverId],
        builtin_groups: detail.lineage.builtin_groups,
        workspace_root: detail.lineage.workspace_root ?? undefined,
        approval_policy: detail.approval_policy,
        title: t("chat.mcpSessionTitle", { title: detail.title || t("chat.newSessionTitle") }),
      });
      onListChanged();
      navigate("chat", d.id);
    } catch (e) {
      setError(errorText(e));
    }
  };

  if (!detail)
    return (
      <div className="chat-loading">
        <header className="chat-top" />
        <Empty>{loadError ?? t("common.loading")}</Empty>
      </div>
    );
  const statusKey = failed ? (detail.last_error?.retry_at ? "status.retryPending" : "status.error") : STATUS[detail.status];
  const status = statusKey ? t(statusKey) : "";
  const planSteps = plan ?? lastPlan(detail.raw) ?? detail.plan;

  return (
    // Mounted per conversation, so switching chats fades the new one in.
    <motion.div ref={chatRootRef} className="chat" initial={{ opacity: 0 }} animate={{ opacity: 1 }} transition={fadeSlow}>
      <div className="chat-main" ref={main}>
        <header className="chat-top">
          <div className="chat-top-left">
            {/* The hidden copy sizes the column, so the input hugs its text in every browser. */}
            <div className="chat-title-fit">
              <span className="chat-title" aria-hidden="true">
                {(title ?? detail.title) || t("chat.titlePlaceholder")}
              </span>
              <input
                ref={titleRef}
                className="chat-title"
                size={1}
                value={title ?? detail.title}
                placeholder={t("chat.titlePlaceholder")}
                title={detail.title}
                onChange={(e) => setTitle(e.target.value)}
                onBlur={() => {
                  if (title !== null && title !== detail.title) patch({ title });
                  setTitle(null);
                }}
                onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
              />
            </div>
          </div>
          <div className="chat-top-right">
            {status &&
              (!failed && detail.status === "needs_approval" ? (
                <button type="button" className="status-chip needs_approval" title={t("status.jumpToPending")} onClick={() => thread.current?.toPending()}>
                  <span className="status-dot" />
                  {status}
                </button>
              ) : (
                <span className={`status-chip ${failed ? "failed" : detail.status}`}>
                  <span className="status-dot" />
                  {status}
                </span>
              ))}
            {planSteps && planSteps.length > 0 && <PlanPill steps={planSteps} />}
            <BgTasksPill
              sessionId={id}
              enabled={!!detail.lineage.workspace_root}
              refreshKey={detail.history.total_count}
              open={bgTasksOpen}
              onOpenChange={setBgTasksOpen}
              onTaskCountChange={handleBgTaskCount}
            />
            <WorkspaceChangesPill
              sessionId={id}
              workspaceRoot={detail.lineage.workspace_root}
              refreshKey={detail.history.total_count}
              open={changesOpen}
              onOpenChange={openChanges}
              onOpenCanvasFile={(path) => void openWorkspaceFileInCanvas(path)}
            />
            {(canvases.length > 0 || canvasOpen) && (
              <button
                type="button"
                className={`btn ghost nowrap ${canvasOpen ? "on" : ""}`}
                onClick={() => {
                  if (canvasOpen) {
                    setCanvasOpen(false);
                  } else if (adhocCanvas) {
                    setInspector(false);
                    setChangesOpen(false);
                    setCanvasOpen(true);
                  } else if (canvases.length > 0) {
                    openCanvasDoc(activeCanvasId ?? canvases[canvases.length - 1].id);
                  }
                }}
                title={t("canvas.title")}
              >
                <span>{t("canvas.title")}</span>
                {canvases.length > 0 && <span className="obs-pill-count">{canvases.length}</span>}
              </button>
            )}
            {conn !== "open" && <span className="pill warn nowrap">{conn === "reconnecting" ? t("status.reconnecting") : t("status.connecting")}</span>}
            <button className={`btn ghost nowrap ${inspector ? "on" : ""}`} onClick={() => openInspector(!inspector)} title={t("chat.inspectorHint")}>
              {t("chat.inspector")}
            </button>
          </div>
        </header>
        <ErrorBar error={error} onDismiss={() => setError(null)} />
        <CanvasOpenContext.Provider value={openCodeInCanvas}>
        <Thread
          handle={thread}
          canvases={canvases}
          activeCanvasId={canvasOpen && !adhocCanvas ? (activeCanvasId ?? canvases[canvases.length - 1]?.id ?? null) : null}
          onOpenCanvas={openCanvasDoc}
          onAway={setAway}
          onQuote={takesInput ? addQuote : undefined}
          onInspect={setInspect}
          detail={detail}
          live={live}
          toolTimes={toolTimes}
          actions={actions}
          subagents={subagents}
          childSessions={childList.data ?? NO_SESSIONS}
          onLoadOlder={loadOlder}
          onTrace={(sid) => {
            setTrace(sid);
            openInspector(true);
          }}
          onAnswer={(callId, content) => send({ type: "approval", call_id: callId, decision: "answer", content })}
          onStartWithMcp={startWithMcp}
          onRetry={async () => {
            try {
              await sessions.retry(id);
              setError(null);
              refresh();
            } catch (e) {
              setError(errorText(e));
            }
          }}
          onCancelAutoRetry={async () => {
            await sessions.cancel(id).catch((e) => setError(errorText(e)));
            refresh();
          }}
          onEditMessage={async (seq, text) => {
            try {
              const forked = await sessions.fork(id, { up_to_seq: seq, message: text });
              onListChanged();
              toast(t("thread.forked"));
              navigate("chat", forked.id);
            } catch (e) {
              setError(errorText(e));
            }
          }}
          onFork={async (upToSeq) => {
            try {
              const forked = await sessions.fork(id, { up_to_seq: upToSeq });
              onListChanged();
              toast(t("thread.forked"));
              navigate("chat", forked.id);
            } catch (e) {
              setError(errorText(e));
            }
          }}
        />
        </CanvasOpenContext.Provider>
        <Composer
          draftKey={id}
          sessionId={id}
          workspaceRoot={detail.lineage.workspace_root}
          busy={busy}
          disabled={detail.status === "halted"}
          compacting={live.compacting}
          commands={commandList.data ?? []}
          policy={detail.approval_policy}
          onPolicy={(p) => patch({ approval_policy: p })}
          reasoning={detail.reasoning_effort ?? "default"}
          effectiveReasoning={detail.effective_reasoning_effort}
          onReasoning={(r) => patch({ reasoning_effort: r })}
          model={detail.model}
          vendor={detail.provider_vendor}
          models={models === "failed" ? [] : models}
          modelsFailed={models === "failed"}
          onModel={async (m) => {
            if (await patch({ model: m })) toast(t("composer.modelSwitched", { model: m }));
          }}
          webSearchSupported={supportsWebSearch(detail.provider_vendor, detail.provider)}
          webSearch={!!detail.effective_server_tools?.web_search?.enabled}
          onWebSearch={async (enabled) => {
            const cur = detail.effective_server_tools ?? {};
            const next: ServerToolConfig = {
              ...cur,
              web_search: enabled ? { ...cur.web_search, enabled: true, max_uses: cur.web_search?.max_uses ?? 5 } : null,
            };
            if (await patch({ enabled_server_tools: next })) {
              toast(enabled ? t("composer.webSearchOn") : t("composer.webSearchOff"));
            }
          }}
          onSend={(text, skills, attachment_ids, mentioned_files) => send({ type: "steer", text, attachment_ids, invoked_skills: skills, mentioned_files })}
          onInterrupt={(text, skills, attachment_ids, mentioned_files) => send({ type: "interrupt", text, attachment_ids, invoked_skills: skills, mentioned_files })}
          quotes={quotes}
          onRemoveQuotes={(ids) => updateDraft(id, (d) => ({ quotes: d.quotes.filter((q) => !ids.includes(q.id)) }))}
          focusSignal={focusSignal}
          above={
            <>
              <ScrollToBottom show={away} live={busy} onClick={() => thread.current?.toBottom()} />
              {touch && <SelectionBar selected={selected} {...selectionHandlers} />}
            </>
          }
          onCommand={runCommand}
          onStop={() => sessions.cancel(id).catch((e) => setError(errorText(e)))}
        />
      </div>
      <AnimatePresence initial={false}>
      {canvasOpen && !inspector && (canvases.length > 0 || adhocCanvas) && (
        <motion.aside
          key="canvas"
          className="canvas-wrap"
          style={{ width: `${canvasWidthPct}%` }}
          aria-label={t("canvas.title")}
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={reduced ? { duration: 0 } : unfold}
        >
          <div
            className={`canvas-resize-handle ${resizingCanvas ? "dragging" : ""}`}
            onPointerDown={startCanvasResize}
            role="separator"
            aria-orientation="vertical"
          />
          <CanvasPane
            sessionId={id}
            hasWorkspace={hasWorkspace}
            canvases={canvases}
            activeId={activeCanvasId}
            activeVersion={activeCanvasVersion}
            adhoc={adhocCanvas}
            onSelectCanvas={openCanvasDoc}
            onReloadWorkspaceFile={openWorkspaceFileInCanvas}
            onAsk={(prompt) => send({ type: "steer", text: prompt })}
            onClose={() => setCanvasOpen(false)}
          />
        </motion.aside>
      )}
      {inspector && (
        // The frame's width moves; the card inside keeps its own, so tables never reflow.
        <motion.aside
          key="inspector"
          className="inspector-wrap"
          aria-label={trace ? t("trace.title") : t("insp.title")}
          initial={{ width: 0, opacity: 0 }}
          animate={{ width: "auto", opacity: 1 }}
          exit={{ width: 0, opacity: 0 }}
          transition={reduced ? { duration: 0 } : unfold}
        >
        <Inspector
          trace={trace}
          onCloseTrace={() => setTrace(null)}
          detail={detail}
          log={log}
          conn={conn}
          onInspect={setInspect}
          compacting={live.compacting}
          onCompact={() =>
            send({ type: "compact" })
              // While a reply is running the request waits for the next safe point.
              .then(() => busy && toast(t("cmdk.compactRequested")))
              .catch(() => {})
          }
          onStop={() => sessions.cancel(id).catch((e) => setError(errorText(e)))}
          onClose={() => {
            setInspector(false);
            setTrace(null);
          }}
        />
        </motion.aside>
      )}
      </AnimatePresence>
      {!touch && <SelectionPopover selected={selected} {...selectionHandlers} />}
      <AnimatePresence>
        {side && (
          <SideAskCard
            key={side.key}
            sessionId={id}
            selected={side.selected}
            onClose={closeSide}
            onQuote={
              takesInput
                ? (answer) => {
                    addQuote(answer);
                    setSide(null);
                  }
                : undefined
            }
            onContinue={continueSideAsk}
          />
        )}
      </AnimatePresence>
      <AnimatePresence>
        {inspect && <SessionTurnInspector key="turn" sessionId={id} turn={inspect} held={detail.usage.per_turn} onClose={() => setInspect(null)} />}
      </AnimatePresence>
    </motion.div>
  );
}
