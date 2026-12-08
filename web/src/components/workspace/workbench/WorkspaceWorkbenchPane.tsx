import { useCallback, useEffect, useState } from "react";
import {
  EtagConflictError,
  workspaceWorkbench,
  type GitStatusResponse,
  type WorkbenchRootInfo,
} from "../../../api/workspaceWorkbench";
import { errorText } from "../../../api";
import { useT } from "../../../i18n";
import { useToast } from "../../common/Toast";
import { FileExplorerTree } from "./FileExplorerTree";
import { MobileFilesView } from "./MobileFilesView";
import { ArrowLeftIcon, SearchIcon, XIcon } from "../../../brand/Icons";
import { EditorArea, type OpenEditorTab } from "./EditorArea";
import { GitBranchSyncBar, GitPanel } from "./GitPanel";
import { formatSelectionRef } from "./diffUtils";
import { CtxIcon } from "./treeIcons";
import { loadSize, saveSize, SIZE_KEYS } from "./workbenchPrefs";

export type WorkbenchMode = "files" | "git";

interface WorkspaceWorkbenchPaneProps {
  sessionId: string;
  mode: WorkbenchMode;
  onModeChange: (mode: WorkbenchMode) => void;
  refreshKey: number;
  changesCount: number;
  onChangesCountChange?: (count: number) => void;
  isPhone: boolean;
  canTerminal: boolean;
  onSwitchInspector: () => void;
  onSwitchTerminal: () => void;
  onQuoteToChat: (text: string) => void;
  onSendToAgent?: (prompt: string) => void;
  onClose: () => void;
  openFileRequest?: { root?: string; path: string; seq: number } | null;
  /** The session runs in its own Git worktree (#106). */
  worktreeActive?: boolean;
  busySession?: boolean;
  onWorktreeChanged?: () => void;
}

export function WorkspaceWorkbenchPane({
  sessionId,
  mode,
  onModeChange,
  refreshKey,
  changesCount,
  onChangesCountChange,
  isPhone,
  canTerminal,
  onSwitchInspector,
  onSwitchTerminal,
  onQuoteToChat,
  onSendToAgent,
  onClose,
  openFileRequest,
  worktreeActive,
  busySession,
  onWorktreeChanged,
}: WorkspaceWorkbenchPaneProps) {
  const t = useT();
  const toast = useToast();
  const [roots, setRoots] = useState<WorkbenchRootInfo[]>([]);
  const [activeRoot, setActiveRoot] = useState("");
  const [tabs, setTabs] = useState<OpenEditorTab[]>([]);
  const [activeTabKey, setActiveTabKey] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [localRefresh, setLocalRefresh] = useState(0);
  const [mobileTab, setMobileTab] = useState<"files" | "editor" | "git">(mode === "git" ? "git" : "files");
  const [gitInitialFile, setGitInitialFile] = useState<{ root: string; path: string } | null>(null);
  const [gitStatus, setGitStatus] = useState<GitStatusResponse | null>(null);
  const [errMsg, setErrMsg] = useState<string | null>(null);
  const [explorerWidth, setExplorerWidth] = useState(() => loadSize(SIZE_KEYS.explorerPx, 244, 168, 480));
  const [resizingExplorer, setResizingExplorer] = useState(false);
  const [explorerCollapsed, setExplorerCollapsed] = useState(false);
  const [browseSeq, setBrowseSeq] = useState(0);

  const startExplorerResize = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const startX = e.clientX;
    const startW = explorerWidth;
    setResizingExplorer(true);
    const onMove = (ev: PointerEvent) => {
      last = Math.max(168, Math.min(480, Math.round(startW + (ev.clientX - startX))));
      setExplorerWidth(last);
    };
    let last = startW;
    const onUp = () => {
      setResizingExplorer(false);
      saveSize(SIZE_KEYS.explorerPx, last);
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  };

  useEffect(() => {
    setMobileTab(mode === "git" ? "git" : "files");
  }, [mode]);

  const loadRoots = useCallback(async () => {
    try {
      const res = await workspaceWorkbench.roots(sessionId);
      setRoots(res.roots);
      setActiveRoot((cur) => {
        if (cur && res.roots.some((r) => r.alias === cur)) return cur;
        return res.roots.find((r) => r.is_primary)?.alias ?? res.roots[0]?.alias ?? "";
      });
    } catch (e) {
      setErrMsg(errorText(e));
    }
  }, [sessionId]);

  useEffect(() => {
    void loadRoots();
  }, [loadRoots, refreshKey, localRefresh]);

  const openFile = useCallback(
    async (root: string, path: string) => {
      const key = `${root}::${path}`;
      const existing = tabs.find((tab) => tab.key === key);
      if (existing) {
        setActiveTabKey(key);
        setActiveRoot(root);
        if (isPhone) setMobileTab("editor");
        return;
      }
      try {
        const res = await workspaceWorkbench.readFile(sessionId, path, root || undefined);
        const tab: OpenEditorTab = {
          key,
          root,
          path: res.path,
          content: res.content,
          savedContent: res.content,
          etag: res.etag,
          sizeBytes: res.size_bytes,
          isBinary: res.is_binary,
          truncated: res.truncated,
          readOnly: res.read_only,
          imageDataUrl: res.image_data_url,
          conflict: null,
        };
        setTabs((prev) => [...prev.filter((x) => x.key !== key), tab]);
        setActiveTabKey(key);
        setActiveRoot(root);
        if (isPhone) setMobileTab("editor");
      } catch (e) {
        setErrMsg(errorText(e));
      }
    },
    [sessionId, tabs, isPhone],
  );

  useEffect(() => {
    if (!openFileRequest) return;
    onModeChange("files");
    void openFile(openFileRequest.root ?? activeRoot, openFileRequest.path);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [openFileRequest?.seq]);

  const saveTab = async (key: string, forceOverwrite = false) => {
    const tab = tabs.find((x) => x.key === key);
    if (!tab) return;
    setSaving(true);
    setErrMsg(null);
    try {
      const res = await workspaceWorkbench.writeFile(sessionId, {
        root: tab.root || undefined,
        path: tab.path,
        content: tab.content,
        expected_etag: forceOverwrite ? undefined : tab.etag,
      });
      setTabs((prev) =>
        prev.map((x) =>
          x.key === key
            ? {
                ...x,
                savedContent: tab.content,
                etag: res.etag,
                sizeBytes: res.size_bytes,
                conflict: null,
              }
            : x,
        ),
      );
      toast(t("wb.saved"));
      setLocalRefresh((n) => n + 1);
    } catch (e) {
      if (e instanceof EtagConflictError) {
        setTabs((prev) => prev.map((x) => (x.key === key ? { ...x, conflict: e.conflict } : x)));
      } else {
        setErrMsg(errorText(e));
      }
    } finally {
      setSaving(false);
    }
  };

  const reloadTab = async (key: string) => {
    const tab = tabs.find((x) => x.key === key);
    if (!tab) return;
    try {
      const res = await workspaceWorkbench.readFile(sessionId, tab.path, tab.root || undefined);
      setTabs((prev) =>
        prev.map((x) =>
          x.key === key
            ? {
                ...x,
                content: res.content,
                savedContent: res.content,
                etag: res.etag,
                sizeBytes: res.size_bytes,
                conflict: null,
              }
            : x,
        ),
      );
    } catch (e) {
      setErrMsg(errorText(e));
    }
  };

  const closeTab = (key: string) => {
    setTabs((prev) => {
      const next = prev.filter((x) => x.key !== key);
      if (activeTabKey === key) {
        setActiveTabKey(next[next.length - 1]?.key ?? null);
      }
      return next;
    });
  };

  const primaryRoot = roots.find((r) => r.alias === activeRoot) ?? roots[0];
  const branchText = gitStatus?.branch ?? primaryRoot?.branch ?? null;
  const badgeText = [primaryRoot?.ssh_host ? `ssh://${primaryRoot.ssh_host}` : null, branchText]
    .filter(Boolean)
    .join(" · ");

  const activeTab = tabs.find((x) => x.key === activeTabKey) ?? null;

  return (
    <section className={`wb-pane ${isPhone ? "wb-mobile" : ""}`} aria-label={t("wb.title")}>
      <header className="wb-header">
        {isPhone ? (
          <>
            <div className="wb-header-left">
              <button type="button" className="wb-icon-btn" onClick={onClose} aria-label={t("wb.back")}>
                <ArrowLeftIcon size={16} />
              </button>
              <span className="wb-header-title">{t("wb.title")}</span>
            </div>
            <div className="wb-header-right">
              {branchText && <span className="wb-env-pill wb-env-pill-sq mono">{branchText}</span>}
              <button
                type="button"
                className="wb-icon-btn"
                aria-label={t("wb.quickOpen")}
                title={t("wb.quickOpen")}
                onClick={() => {
                  setMobileTab("files");
                  onModeChange("files");
                  setBrowseSeq((n) => n + 1);
                }}
              >
                <SearchIcon size={16} />
              </button>
            </div>
          </>
        ) : (
          <>
            <div className="wb-mode-tabs">
              <button
                type="button"
                className={`wb-mode-tab ${mode === "files" ? "active" : ""}`}
                onClick={() => onModeChange("files")}
              >
                {t("wb.files")}
              </button>
              <button
                type="button"
                className={`wb-mode-tab ${mode === "git" ? "active" : ""}`}
                onClick={() => onModeChange("git")}
              >
                <span>{t("wb.git")}</span>
                {changesCount > 0 && <span className="wb-count-pill mono">{changesCount}</span>}
              </button>
              <button type="button" className="wb-mode-tab muted" onClick={onSwitchInspector}>
                {t("wb.inspect")}
              </button>
              {canTerminal && (
                <button type="button" className="wb-mode-tab muted" onClick={onSwitchTerminal}>
                  {t("wb.terminal")}
                </button>
              )}
            </div>
            <div className="wb-header-right">
              {mode === "git" && (!gitStatus || gitStatus.is_git_repo) ? (
                <GitBranchSyncBar
                  sessionId={sessionId}
                  activeRoot={activeRoot}
                  status={gitStatus}
                  onMutated={() => setLocalRefresh((n) => n + 1)}
                  onError={setErrMsg}
                  onToast={toast}
                />
              ) : (
                badgeText && <span className="wb-env-pill mono">{badgeText}</span>
              )}
            </div>
            <button type="button" className="wb-icon-btn wb-close-btn" onClick={onClose} aria-label={t("wb.close")}>
              <XIcon size={15} />
            </button>
          </>
        )}
      </header>

      {isPhone && (
        <div className="wb-mobile-switcher">
          <div className="wb-seg wb-seg-3">
            <button
              type="button"
              className={mobileTab === "files" ? "active" : ""}
              onClick={() => {
                setMobileTab("files");
                onModeChange("files");
              }}
            >
              {t("wb.files")}
            </button>
            <button
              type="button"
              className={mobileTab === "editor" ? "active" : ""}
              onClick={() => {
                setMobileTab("editor");
                onModeChange("files");
              }}
            >
              {t("wb.editor")}
            </button>
            <button
              type="button"
              className={mobileTab === "git" ? "active" : ""}
              onClick={() => {
                setMobileTab("git");
                onModeChange("git");
              }}
            >
              {t("wb.git")}
              {changesCount > 0 ? ` (${changesCount})` : ""}
            </button>
          </div>
        </div>
      )}

      {errMsg && (
        <div className="wb-err-banner">
          <span>{errMsg}</span>
          <button type="button" onClick={() => setErrMsg(null)} aria-label={t("wb.close")}>
            <XIcon size={13} />
          </button>
        </div>
      )}

      <div className="wb-body">
        {(isPhone ? mobileTab === "git" : mode === "git") ? (
          <GitPanel
            sessionId={sessionId}
            roots={roots}
            activeRoot={activeRoot}
            onSelectRoot={setActiveRoot}
            refreshKey={refreshKey + localRefresh}
            isPhone={isPhone}
            initialFile={gitInitialFile}
            onStatusChanged={(count, st) => {
              setGitStatus(st);
              onChangesCountChange?.(count);
            }}
            onSendReviewComment={(prompt) => {
              if (onSendToAgent) onSendToAgent(prompt);
              else onQuoteToChat(prompt);
            }}
            onError={setErrMsg}
            onToast={toast}
            worktreeActive={worktreeActive}
            busySession={busySession}
            onWorktreeChanged={onWorktreeChanged}
          />
        ) : isPhone ? (
          mobileTab === "files" ? (
            <MobileFilesView
              sessionId={sessionId}
              roots={roots}
              activeRoot={activeRoot}
              activePath={activeTab?.path ?? null}
              refreshKey={refreshKey + localRefresh}
              browseSeq={browseSeq}
              onOpenFile={(r, p) => void openFile(r, p)}
              onQuoteToChat={onQuoteToChat}
              onChanged={() => setLocalRefresh((n) => n + 1)}
              onError={setErrMsg}
              onToast={toast}
            />
          ) : (
            <EditorArea
              tabs={tabs}
              activeKey={activeTabKey}
              saving={saving}
              onSelectTab={setActiveTabKey}
              onCloseTab={closeTab}
              onChangeContent={(k, next) =>
                setTabs((prev) => prev.map((x) => (x.key === k ? { ...x, content: next } : x)))
              }
              onSave={(k, force) => void saveTab(k, force)}
              onReload={(k) => void reloadTab(k)}
              onCompareDiff={(tab) => {
                setGitInitialFile({ root: tab.root, path: tab.path });
                onModeChange("git");
              }}
              onQuoteSelection={(tab, sel) => {
                const ref = formatSelectionRef(tab.path, sel.startLine, sel.endLine, tab.root || undefined);
                onQuoteToChat(`${ref}\n\`\`\`\n${sel.text}\n\`\`\``);
                toast(t("wb.quoteToChat"));
              }}
            />
          )
        ) : (
          <div
            className={`wb-files-split ${explorerCollapsed ? "sidebar-collapsed" : ""}`}
            style={{ gridTemplateColumns: explorerCollapsed ? "minmax(0, 1fr)" : `${explorerWidth}px minmax(0, 1fr)` }}
          >
            {!explorerCollapsed && (
              <FileExplorerTree
                sessionId={sessionId}
                roots={roots}
                activeRoot={activeRoot}
                activePath={activeTab?.path ?? null}
                refreshKey={refreshKey + localRefresh}
                onSelectFile={(r, p) => void openFile(r, p)}
                onQuotePath={(r, p) => onQuoteToChat(r ? `@${r}/${p}` : `@${p}`)}
                onChanged={() => setLocalRefresh((n) => n + 1)}
                onError={setErrMsg}
                onCollapse={() => setExplorerCollapsed(true)}
              />
            )}
            <div className="wb-split-right">
              {!explorerCollapsed && (
                <div
                  className={`wb-split-resizer ${resizingExplorer ? "dragging" : ""}`}
                  onPointerDown={startExplorerResize}
                  role="separator"
                  aria-orientation="vertical"
                />
              )}
              <EditorArea
                leading={
                  explorerCollapsed ? (
                    <button
                      type="button"
                      className="wb-square-btn sm"
                      title={t("wb.expandFileList")}
                      aria-label={t("wb.expandFileList")}
                      onClick={() => setExplorerCollapsed(false)}
                    >
                      <CtxIcon kind="panelOpen" />
                    </button>
                  ) : undefined
                }
                tabs={tabs}
                activeKey={activeTabKey}
                saving={saving}
                onSelectTab={setActiveTabKey}
                onCloseTab={closeTab}
                onChangeContent={(k, next) =>
                  setTabs((prev) => prev.map((x) => (x.key === k ? { ...x, content: next } : x)))
                }
                onSave={(k, force) => void saveTab(k, force)}
                onReload={(k) => void reloadTab(k)}
                onCompareDiff={(tab) => {
                  setGitInitialFile({ root: tab.root, path: tab.path });
                  onModeChange("git");
                }}
                onQuoteSelection={(tab, sel) => {
                  const ref = formatSelectionRef(tab.path, sel.startLine, sel.endLine, tab.root || undefined);
                  onQuoteToChat(`${ref}\n\`\`\`\n${sel.text}\n\`\`\``);
                  toast(t("wb.quoteToChat"));
                }}
              />
            </div>
          </div>
        )}
      </div>
    </section>
  );
}
