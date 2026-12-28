/** Plugins: skills, presets, MCP servers, hooks, triggers and sandboxed UI in one directory (#43). */

import { request } from "./client";

export interface PluginCommand {
  section: string;
  command: string;
  note: string;
}

export interface PluginHook {
  events: string[];
  match_tools: string[];
  mode: "oneshot" | "persistent";
  command: string;
  timeout_ms: number;
}

export interface Plugin {
  id: string;
  name: string;
  version: string;
  description: string;
  dir: string;
  /** `dir` with the home directory as `~`. */
  short_dir: string;
  /** `git`, `link` or `local`. */
  source: string;
  source_url?: string | null;
  enabled: boolean;
  /** Its commands are not the ones the user agreed to: nothing of it runs. */
  needs_review: boolean;
  digest: string;
  commands: PluginCommand[];
  skills: string[];
  presets: string[];
  /** The manifest's entries (`stickers/cats`). */
  sticker_packs: string[];
  mcp_servers: { name: string; command: string }[];
  hooks: PluginHook[];
  ui_renderers: { tool: string; entry: string }[];
  chat_scenes?: { id: string; name: string; entry: string; schedule?: string }[];
  channels: { kind: string; command: string; capabilities: string[] }[];
  triggers: { id: string; kind: string; command: string }[];
  /** `@prefix:` mention sources (#252). */
  context_providers?: { id: string; prefix: string; label?: string; command: string }[];
}

export interface PluginList {
  dir: string;
  plugins: Plugin[];
  broken: { id: string; dir: string; error: string }[];
  warnings: string[];
}

export interface HookRun {
  id: number;
  plugin_id: string;
  event: string;
  mode: string;
  tool?: string | null;
  call_id?: string | null;
  action: "allow" | "block" | "modify" | "append" | "error";
  detail?: string | null;
  duration_ms: number;
  created_at: string;
}

export interface UiRenderer {
  plugin_id: string;
  /** `<server>:<tool>`, or a builtin tool's name. */
  tool: string;
  entry: string;
}

/** A chat scene of an active plugin (#309). */
export interface PluginScene {
  plugin_id: string;
  id: string;
  name: string;
  schedule?: string | null;
}

/** Dispatched on `window` when plugins were added, removed, switched or reloaded. */
export const PLUGINS_CHANGED = "oort:plugins-changed";

async function changed<T>(p: Promise<T>): Promise<T> {
  const out = await p;
  window.dispatchEvent(new Event(PLUGINS_CHANGED));
  return out;
}

const at = (id: string) => `/plugins/${encodeURIComponent(id)}`;

export const plugins = {
  list: () => request<PluginList>("GET", "/plugins"),
  reload: () => changed(request<PluginList>("POST", "/plugins/reload")),
  install: (url: string) => changed(request<Plugin>("POST", "/plugins/install", { url })),
  link: (path: string) => changed(request<Plugin>("POST", "/plugins/link", { path })),
  enable: (id: string, digest: string) => changed(request<Plugin>("POST", `${at(id)}/enable`, { digest })),
  disable: (id: string) => changed(request<Plugin>("POST", `${at(id)}/disable`)),
  update: (id: string) => changed(request<Plugin>("POST", `${at(id)}/update`)),
  remove: (id: string) => changed(request<void>("DELETE", at(id))),
  hookRuns: (id: string) => request<HookRun[]>("GET", `${at(id)}/hook-runs`),
  sessionHookRuns: (id: string) => request<HookRun[]>("GET", `/sessions/${encodeURIComponent(id)}/hook-runs`),
  renderers: () => request<UiRenderer[]>("GET", "/plugins/renderers"),
  scenes: () => request<PluginScene[]>("GET", "/plugins/scenes"),
  sceneUrl: (pluginId: string, id: string) => `/api${at(pluginId)}/scene?id=${encodeURIComponent(id)}`,
  rendererUrl: (r: UiRenderer) => `/api${at(r.plugin_id)}/renderer?tool=${encodeURIComponent(r.tool)}`,
};
