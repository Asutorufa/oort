import { useCallback, useEffect, useRef, useState } from "react";
import { errorText } from "../../../api";
import { workspaceLsp, type DefinitionLocation, type NavKind } from "../../../api/workspaceLsp";
import { useT } from "../../../i18n";
import { useToast } from "../../common/Toast";
import {
  isOwnLocation,
  otherLocations,
  pushNavJump,
  stepNavBack,
  stepNavForward,
  type NavHistoryState,
  type NavPoint,
} from "./codeNav";
import type { OpenEditorTab } from "./EditorArea";
import type { CodePosition, LocationPickerState } from "./editorCode";

export type OpenFile = (
  root: string,
  path: string,
  target?: { line: number; col?: number },
  /** Worktree to open it in; `null` for none. Defaults to the inspected one. */
  worktreeId?: string | null,
  /** It was picked among the tabs, not in the file tree. */
  viaTabs?: boolean,
) => Promise<void>;

const EMPTY_MESSAGE = {
  definition: "wb.noDefinition",
  references: "wb.noReferences",
  implementation: "wb.noImplementation",
  type_definition: "wb.noTypeDefinition",
  incoming_calls: "wb.noIncomingCalls",
  outgoing_calls: "wb.noOutgoingCalls",
} as const;

/** Jumps between code locations, the picker for several of them, and the back/forward history. */
export function useCodeNavigation({
  sessionId,
  activeTab,
  openFile,
  initialHistory,
  onError,
}: {
  sessionId: string;
  activeTab: OpenEditorTab | null;
  openFile: OpenFile;
  initialHistory: NavHistoryState;
  onError: (message: string) => void;
}) {
  const t = useT();
  const toast = useToast();
  const [history, setHistory] = useState(initialHistory);
  const [busy, setBusy] = useState(false);
  const [picker, setPicker] = useState<LocationPickerState | null>(null);
  const inFlight = useRef<AbortController | null>(null);

  /** Closes the picker and drops an answer that is still on its way. */
  const dismiss = useCallback(() => {
    inFlight.current?.abort();
    inFlight.current = null;
    setBusy(false);
    setPicker(null);
  }, []);

  // Leaving the document makes a pending answer pointless.
  const activeKey = activeTab?.key;
  useEffect(() => dismiss, [activeKey, dismiss]);

  const jump = useCallback(
    (tab: OpenEditorTab, from: { line: number; col: number }, loc: DefinitionLocation) => {
      dismiss();
      // Only locations of the same root can be in the worktree the tab shows.
      const worktreeId = loc.root === tab.root ? tab.worktreeId : undefined;
      setHistory((cur) =>
        pushNavJump(
          cur,
          { root: tab.root, worktreeId: tab.worktreeId, path: tab.path, line: from.line, col: from.col },
          { root: loc.root, worktreeId, path: loc.path, line: loc.line, col: loc.col },
        ),
      );
      void openFile(loc.root, loc.path, { line: loc.line, col: loc.col }, worktreeId ?? null);
    },
    [dismiss, openFile],
  );

  const navigate = useCallback(
    async (tab: OpenEditorTab, kind: NavKind, at: CodePosition) => {
      dismiss();
      const ctl = new AbortController();
      inFlight.current = ctl;
      setBusy(true);
      const ask = (k: NavKind) =>
        workspaceLsp.navigate(
          sessionId,
          k,
          {
            root: tab.root || undefined,
            worktree: tab.worktreeId,
            path: tab.path,
            line: at.line,
            col: at.col,
            symbol: at.symbol || undefined,
            line_text: at.lineText,
            content: tab.content,
          },
          ctl.signal,
        );
      const here = { root: tab.root, path: tab.path, ...at };
      try {
        let shown = kind;
        let res = await ask(kind);
        // Already on the definition: show where it is used instead.
        if (kind === "definition" && isOwnLocation(res.locations, here)) {
          shown = "references";
          res = await ask(shown);
        }
        if (ctl.signal.aborted) return;
        // The place the cursor is at is no destination.
        const items = shown === "references" ? otherLocations(res.locations, here) : res.locations;
        if (items.length === 0) {
          toast(t(EMPTY_MESSAGE[shown]));
        } else if (items.length === 1) {
          jump(tab, at, items[0]);
        } else {
          setPicker({
            kind: shown,
            items,
            at,
            truncated: !!res.truncated,
            heuristic: res.source === "heuristic",
          });
        }
      } catch (e) {
        if (!ctl.signal.aborted) onError(errorText(e));
      } finally {
        if (inFlight.current === ctl) {
          inFlight.current = null;
          setBusy(false);
        }
      }
    },
    [dismiss, jump, onError, sessionId, t, toast],
  );

  const step = (to: { state: NavHistoryState; target: NavPoint | null }) => {
    if (!to.target) return;
    const { root, path, line, col, worktreeId } = to.target;
    dismiss();
    setHistory(to.state);
    void openFile(root, path, { line, col }, worktreeId ?? null);
  };

  return {
    history,
    busy,
    picker,
    dismiss,
    jump,
    navigate,
    back: history.index > 0 ? () => step(stepNavBack(history)) : undefined,
    forward:
      history.index >= 0 && history.index < history.entries.length - 1
        ? () => step(stepNavForward(history))
        : undefined,
  };
}
