/**
 * The "Connect My Apps" catalog (#255): everyday apps as one-click cards, each backed by an
 * ordinary MCP server (OAuth 2.1 or a token) or an IM channel. The card hides transports and
 * config; the MCP server it creates is the same one Settings → Tools & MCP lists, under the
 * connector's server name, so advanced users can still inspect and edit it.
 *
 * Pure (no React, no API) so it can be tested with `node --test`.
 */

export type ConnectorId = "gmail" | "google_calendar" | "telegram" | "notion" | "web_reader" | "documents" | "browser";

/** How a card connects. */
export type ConnectorSetup =
  /** A remote MCP server. Without a known `url` the person pastes their connector's link. */
  | { type: "remote"; url?: string; auth: "oauth" | "token_or_oauth" }
  /** A local MCP server started on this machine; `folder` asks which folder it may use;
   * `browser` asks how to reach Chrome (#262). */
  | { type: "local"; command: string; args: string[]; folder?: boolean; browser?: boolean }
  /** Not an MCP server: an IM channel (Settings → Notifications). */
  | { type: "channel"; kind: string };

export interface Permission {
  /** i18n key of the plain-language line. */
  key: string;
  /** Always waits for the person's approval (enforced by the approval policy, not the card). */
  ask?: boolean;
}

export interface Connector {
  id: ConnectorId;
  /** Name of the MCP server the card creates and looks for. */
  serverName: string;
  setup: ConnectorSetup;
  permissions: Permission[];
  /** i18n keys of example requests. */
  examples: string[];
}

export const CONNECTORS: readonly Connector[] = [
  {
    id: "gmail",
    serverName: "gmail",
    setup: { type: "remote", auth: "token_or_oauth" },
    permissions: [{ key: "apps.perm.gmail.read" }, { key: "apps.perm.gmail.draft" }, { key: "apps.perm.gmail.send", ask: true }],
    examples: ["apps.ex.gmail.1", "apps.ex.gmail.2"],
  },
  {
    id: "google_calendar",
    serverName: "google-calendar",
    setup: { type: "remote", auth: "token_or_oauth" },
    permissions: [{ key: "apps.perm.calendar.read" }, { key: "apps.perm.calendar.write", ask: true }],
    examples: ["apps.ex.calendar.1", "apps.ex.calendar.2"],
  },
  {
    id: "telegram",
    serverName: "telegram",
    setup: { type: "channel", kind: "telegram" },
    permissions: [{ key: "apps.perm.telegram.notify" }, { key: "apps.perm.telegram.chat" }],
    examples: ["apps.ex.telegram.1"],
  },
  {
    id: "notion",
    serverName: "notion",
    setup: { type: "remote", url: "https://mcp.notion.com/mcp", auth: "oauth" },
    permissions: [{ key: "apps.perm.notion.search" }, { key: "apps.perm.notion.write", ask: true }],
    examples: ["apps.ex.notion.1", "apps.ex.notion.2"],
  },
  {
    id: "web_reader",
    serverName: "web-reader",
    setup: { type: "local", command: "uvx", args: ["mcp-server-fetch"] },
    permissions: [{ key: "apps.perm.web.read" }],
    examples: ["apps.ex.web.1", "apps.ex.web.2"],
  },
  {
    id: "documents",
    serverName: "documents",
    setup: { type: "local", command: "npx", args: ["-y", "@modelcontextprotocol/server-filesystem"], folder: true },
    permissions: [{ key: "apps.perm.docs.read" }, { key: "apps.perm.docs.write", ask: true }],
    examples: ["apps.ex.docs.1"],
  },
  {
    id: "browser",
    serverName: "browser",
    setup: { type: "local", command: "npx", args: ["-y", "chrome-devtools-mcp@latest"], browser: true },
    permissions: [{ key: "apps.perm.browser.read" }, { key: "apps.perm.browser.act", ask: true }],
    examples: ["apps.ex.browser.1", "apps.ex.browser.2"],
  },
];

/** The parts of an MCP server / channel the catalog looks at. */
export interface ServerLike {
  id: string;
  name: string;
  is_enabled: boolean;
  args?: string[];
  oauth?: { status: "connected" | "auth_required" } | null;
  auth?: { type: string };
}
export interface ChannelLike {
  id: string;
  kind: string;
  enabled: boolean;
}

export type ConnectorStatus =
  | { state: "disconnected" }
  /** Added, but its sign-in is missing or expired. */
  | { state: "needs_auth"; serverId: string }
  /** Added and switched off. */
  | { state: "paused"; serverId: string }
  | { state: "connected"; serverId: string; detail?: string };

export function connectorStatus(c: Connector, servers: readonly ServerLike[], channels: readonly ChannelLike[]): ConnectorStatus {
  if (c.setup.type === "channel") {
    const kind = c.setup.kind;
    const ch = channels.find((x) => x.kind === kind && x.enabled) ?? channels.find((x) => x.kind === kind);
    if (!ch) return { state: "disconnected" };
    return ch.enabled ? { state: "connected", serverId: ch.id } : { state: "paused", serverId: ch.id };
  }
  const s = servers.find((x) => x.name === c.serverName);
  if (!s) return { state: "disconnected" };
  if (!s.is_enabled) return { state: "paused", serverId: s.id };
  if (s.auth?.type === "oauth" && s.oauth?.status !== "connected") return { state: "needs_auth", serverId: s.id };
  // The folder a Documents card was given is its last argument.
  const detail = c.setup.type === "local" && c.setup.folder ? s.args?.[s.args.length - 1] : undefined;
  return { state: "connected", serverId: s.id, detail };
}

export interface ConnectInput {
  /** The connector's link, for remote cards without a known one. */
  url?: string;
  /** An access token instead of an OAuth sign-in. */
  token?: string;
  /** The folder a local card may use. */
  folder?: string;
  /** Browser card: a Chrome reachable over its debugging port (a server, a container). */
  browserUrl?: string;
  /** Browser card, without `browserUrl`: attach to the person's running Chrome. */
  autoConnect?: boolean;
}

/** Runtime a local card needs on this machine (checked before connecting). */
export function connectorRuntime(c: Connector, input: ConnectInput = {}): { command: string; chrome: boolean } | null {
  const s = c.setup;
  if (s.type !== "local") return null;
  return { command: s.command, chrome: !!s.browser && !input.browserUrl?.trim() };
}

/** Default flags for a headless Chrome: desktop viewport + SwiftShader WebGL. */
export const HEADLESS_BROWSER_ARGS: readonly string[] = [
  "--headless",
  "--viewport=1280x720",
  "--chromeArg=--use-gl=angle",
  "--chromeArg=--use-angle=swiftshader",
  "--chromeArg=--enable-unsafe-swiftshader",
  "--chromeArg=--enable-webgl",
  "--chromeArg=--ignore-gpu-blocklist",
];

/** The browser card's own flags: a remote Chrome, the running one, or a headless one. */
export function browserArgs(input: ConnectInput): string[] | { error: string } {
  const url = input.browserUrl?.trim();
  if (url) return /^(https?|wss?):\/\/\S+$/i.test(url) ? ["--browserUrl", url] : { error: "apps.err.browserUrl" };
  return input.autoConnect ? ["--autoConnect"] : [...HEADLESS_BROWSER_ARGS];
}

/** What the card asks for before it can connect. */
export function connectNeeds(c: Connector): { url: boolean; token: boolean; folder: boolean; browser: boolean } {
  const s = c.setup;
  return {
    url: s.type === "remote" && !s.url,
    token: s.type === "remote" && s.auth === "token_or_oauth",
    folder: s.type === "local" && !!s.folder,
    browser: s.type === "local" && !!s.browser,
  };
}

/** The MCP server a card creates, or an error key when the input is not enough. */
export function serverInput(
  c: Connector,
  input: ConnectInput,
):
  | { ok: true; body: { name: string; transport: "streamable_http" | "stdio"; url?: string; command?: string; args?: string[]; auth: { type: "none" } | { type: "oauth" } | { type: "bearer"; token: string }; is_enabled: true }; oauth: boolean }
  | { ok: false; error: string } {
  const s = c.setup;
  if (s.type === "channel") return { ok: false, error: "apps.err.channel" };
  if (s.type === "local") {
    const folder = input.folder?.trim();
    if (s.folder && !folder) return { ok: false, error: "apps.err.folder" };
    const extra = s.browser ? browserArgs(input) : folder ? [folder] : [];
    if (!Array.isArray(extra)) return { ok: false, error: extra.error };
    return {
      ok: true,
      oauth: false,
      body: { name: c.serverName, transport: "stdio", command: s.command, args: [...s.args, ...extra], auth: { type: "none" }, is_enabled: true },
    };
  }
  const url = (s.url ?? input.url ?? "").trim();
  if (!/^https?:\/\/\S+$/i.test(url)) return { ok: false, error: "apps.err.url" };
  const token = input.token?.trim();
  const auth = token ? { type: "bearer" as const, token } : { type: "oauth" as const };
  return { ok: true, oauth: !token, body: { name: c.serverName, transport: "streamable_http", url, auth, is_enabled: true } };
}

/** How many cards are connected (the header pill). */
export const connectedCount = (statuses: readonly ConnectorStatus[]) => statuses.filter((s) => s.state === "connected").length;
