import { createContext, useCallback, useContext, useEffect, useMemo, useState } from "react";
import { plugins, PLUGINS_CHANGED, type HookRun, type UiRenderer } from "../../../api/plugins";
import type { ToolCall, ToolResult } from "../../../api/types";
import { useResource } from "../../../hooks/useResource";
import { shownCall } from "../../../lib/toolCall";

/** A tool call whose result a plugin draws in the side pane. */
export interface RenderedCall {
  call: ToolCall;
  result: ToolResult;
  renderer: UiRenderer;
  /** What hooks added below the tool's own result. */
  appended: string[];
}

interface PluginUi {
  /** What plugin hooks did to each tool call, oldest first. */
  hooks: ReadonlyMap<string, HookRun[]>;
  rendererFor: (call: ToolCall) => UiRenderer | undefined;
  open: (target: RenderedCall) => void;
}

export const PluginUiContext = createContext<PluginUi>({ hooks: new Map(), rendererFor: () => undefined, open: () => {} });
export const usePluginUi = () => useContext(PluginUiContext);

/** `tool` of a `[[ui_renderers]]` entry: `<server>:<tool>`, or a builtin tool's name. */
export const rendererName = (call: ToolCall) => shownCall(call).name.replace(" · ", ":");

const NO_RUNS: HookRun[] = [];
const NO_RENDERERS: UiRenderer[] = [];

/** Plugin state of one chat (#43): hook runs, sandboxed renderers and the open pane. */
export function usePluginUiState(sessionId: string, historyLength: number | undefined, onOpen: () => void) {
  const { data, reload } = useResource(() => plugins.sessionHookRuns(sessionId));
  const renderers = useResource(plugins.renderers);
  const [target, setTarget] = useState<RenderedCall | null>(null);
  const runs = data ?? NO_RUNS;
  const list = renderers.data ?? NO_RENDERERS;

  useEffect(() => {
    if (historyLength) void reload();
  }, [historyLength, reload]);
  const reloadRenderers = renderers.reload;
  useEffect(() => {
    const update = () => void reloadRenderers();
    window.addEventListener(PLUGINS_CHANGED, update);
    return () => window.removeEventListener(PLUGINS_CHANGED, update);
  }, [reloadRenderers]);

  const open = useCallback(
    (next: RenderedCall) => {
      onOpen();
      setTarget(next);
    },
    [onOpen],
  );
  const env = useMemo<PluginUi>(() => {
    const hooks = new Map<string, HookRun[]>();
    for (const r of [...runs].sort((a, b) => a.id - b.id)) {
      if (!r.call_id) continue;
      const held = hooks.get(r.call_id);
      if (held) held.push(r);
      else hooks.set(r.call_id, [r]);
    }
    return { hooks, rendererFor: (call) => list.find((r) => r.tool === rendererName(call)), open };
  }, [runs, list, open]);
  return { env, runs, target, close: useCallback(() => setTarget(null), []) };
}
