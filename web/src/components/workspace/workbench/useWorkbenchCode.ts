import { useCallback, useMemo } from "react";
import { errorText } from "../../../api";
import { workspaceLsp } from "../../../api/workspaceLsp";
import { useT } from "../../../i18n";
import { useToast } from "../../common/Toast";
import type { NavHistoryState } from "./codeNav";
import { formatDiagnosticsPrompt } from "./diffUtils";
import type { OpenEditorTab } from "./EditorArea";
import { NO_LSP_FEATURES, type CodePosition, type EditorCode } from "./editorCode";
import { useCodeNavigation, type OpenFile } from "./useCodeNavigation";
import { useLspDocument } from "./useLspDocument";

/** Code navigation and language server features for the active editor tab. */
export function useWorkbenchCode({
  sessionId,
  tabs,
  activeTab,
  openFile,
  refreshKey,
  initialHistory,
  onError,
  onRenamed,
  onSendToAgent,
}: {
  sessionId: string;
  tabs: OpenEditorTab[];
  activeTab: OpenEditorTab | null;
  openFile: OpenFile;
  refreshKey: number;
  initialHistory: NavHistoryState;
  onError: (message: string) => void;
  /** Files written by a rename. */
  onRenamed: (tabKeys: string[]) => void;
  onSendToAgent: (prompt: string) => void;
}): { code: EditorCode | null; history: NavHistoryState } {
  const t = useT();
  const toast = useToast();
  const nav = useCodeNavigation({ sessionId, activeTab, openFile, initialHistory, onError });
  const lsp = useLspDocument(sessionId, activeTab, refreshKey);
  const { navigate, jump } = nav;

  /** Requests about the active document, stable while it does not change. */
  const requests = useMemo(() => {
    const tab = activeTab;
    if (!tab) return null;
    const doc = {
      root: tab.root || undefined,
      worktree: tab.worktreeId,
      path: tab.path,
      content: tab.content,
    };
    const position = (at: CodePosition) => ({ ...doc, line: at.line, col: at.col });
    return {
      hover: async (at: CodePosition, signal: AbortSignal) =>
        (await workspaceLsp.hover(sessionId, position(at), signal)).contents ?? null,
      symbols: async (query: string | null, signal: AbortSignal) =>
        (await workspaceLsp.symbols(sessionId, { ...doc, query: query ?? undefined }, signal)).symbols,
      format: async () => {
        try {
          const res = await workspaceLsp.format(sessionId, doc);
          if (!res.changed) toast(t("wb.alreadyFormatted"));
          return res.changed ? res.content : null;
        } catch (e) {
          onError(errorText(e));
          return null;
        }
      },
      canRename: async (at: CodePosition) => {
        try {
          if ((await workspaceLsp.renameSymbol(sessionId, position(at))).ok) return true;
        } catch {
          // Servers also refuse with an error.
        }
        toast(t("wb.cannotRename"), "warn");
        return false;
      },
    };
  }, [activeTab, onError, sessionId, t, toast]);

  const rename = useCallback(
    async (at: CodePosition, newName: string) => {
      if (!activeTab) return false;
      // The files are changed on disk, which unsaved buffers do not match.
      if (tabs.some((x) => !x.evicted && x.content !== x.savedContent)) {
        toast(t("wb.renameSaveFirst"), "warn");
        return false;
      }
      try {
        const res = await workspaceLsp.renameSymbol(sessionId, {
          root: activeTab.root || undefined,
          worktree: activeTab.worktreeId,
          path: activeTab.path,
          content: activeTab.content,
          line: at.line,
          col: at.col,
          new_name: newName,
        });
        if (!res.ok) {
          toast(t("wb.cannotRename"), "warn");
          return false;
        }
        const written = (x: OpenEditorTab) =>
          res.files.some(
            (f) =>
              f.root === x.root &&
              f.path === x.path &&
              (f.root !== activeTab.root || x.worktreeId === activeTab.worktreeId),
          );
        onRenamed(tabs.filter((x) => !x.evicted && written(x)).map((x) => x.key));
        toast(
          t("wb.renamedSymbol", {
            count: res.files.reduce((n, f) => n + f.edits, 0),
            files: res.files.length,
          }),
        );
        return true;
      } catch (e) {
        onError(errorText(e));
        return false;
      }
    },
    [activeTab, onError, onRenamed, sessionId, t, tabs, toast],
  );

  if (!activeTab || !requests) return { code: null, history: nav.history };
  const features = lsp?.features ?? NO_LSP_FEATURES;
  return {
    history: nav.history,
    code: {
      ...requests,
      picker: nav.picker,
      busy: nav.busy,
      lsp,
      features,
      navigate: (kind, at) => void navigate(activeTab, kind, at),
      pick: (loc) => nav.picker && jump(activeTab, nav.picker.at, loc),
      dismiss: nav.dismiss,
      back: nav.back,
      forward: nav.forward,
      openSymbol: (symbol, from) => jump(activeTab, from, symbol),
      rename,
      sendDiagnostics: (diagnostics) =>
        onSendToAgent(formatDiagnosticsPrompt(activeTab.path, diagnostics, activeTab.root || undefined)),
    },
  };
}
