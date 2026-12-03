/** Remote SSH workspaces (#100): `Settings → SSH hosts`, probes and `~/.ssh/config` import. */

import { request } from "./client";

export type StrictHostKey = "yes" | "accept-new";

/** A saved host. Only connection settings: private keys are never stored. */
export interface SshHost {
  id: string;
  name: string;
  host: string;
  port: number | null;
  username: string | null;
  identity_file: string | null;
  proxy_jump: string | null;
  default_path: string | null;
  strict_host_key: StrictHostKey;
  created_at: string;
  updated_at: string;
}

export interface SshHostInput {
  name: string;
  host: string;
  port?: number | null;
  username?: string | null;
  identity_file?: string | null;
  proxy_jump?: string | null;
  default_path?: string | null;
  strict_host_key?: StrictHostKey;
}

export type SshErrorKind = "host_key_mismatch" | "host_key_unknown" | "auth_failed" | "unreachable" | "other";

export interface SshDiagnosis {
  kind: SshErrorKind;
  message: string;
  received_fingerprint?: string;
}

export interface SshProbeReport {
  ok: boolean;
  connect_ms: number;
  rtt_ms?: number;
  os?: string;
  tools: { name: string; version: string }[];
  default_path_exists?: boolean;
  known_host_key?: string;
  error?: SshDiagnosis;
  hint_command?: string;
  resolved?: string;
}

/** A non-wildcard `Host` entry of `~/.ssh/config`. */
export interface SshConfigHost {
  alias: string;
  hostname: string | null;
  user: string | null;
  port: number | null;
  proxy_jump: string | null;
  identity_file: string | null;
}

/** Dispatched on `window` whenever hosts are created, updated or deleted. */
export const SSH_HOSTS_CHANGED = "oort:ssh-hosts-changed";
const changed = () => window.dispatchEvent(new Event(SSH_HOSTS_CHANGED));

const at = (id: string) => `/ssh/hosts/${encodeURIComponent(id)}`;

export const ssh = {
  list: () => request<SshHost[]>("GET", "/ssh/hosts"),
  create: async (input: SshHostInput) => {
    const host = await request<SshHost>("POST", "/ssh/hosts", input);
    changed();
    return host;
  },
  update: async (id: string, input: SshHostInput) => {
    const host = await request<SshHost>("PATCH", at(id), input);
    changed();
    return host;
  },
  remove: async (id: string) => {
    await request<void>("DELETE", at(id));
    changed();
  },
  test: (id: string) => request<SshProbeReport>("POST", `${at(id)}/test`),
  testDraft: (input: SshHostInput) => request<SshProbeReport>("POST", "/ssh/hosts/test", input),
  status: (id: string) => request<{ connected: boolean }>("GET", `${at(id)}/status`),
  reconnect: (id: string) => request<SshProbeReport>("POST", `${at(id)}/reconnect`),
  configHosts: () => request<SshConfigHost[]>("GET", "/ssh/config-hosts"),
};

/** `user@host:port`, as shown under a host's name. */
export function sshAddress(h: Pick<SshHost, "host" | "username" | "port">): string {
  return `${h.username ? `${h.username}@` : ""}${h.host}${h.port && h.port !== 22 ? `:${h.port}` : ""}`;
}

/** `ssh://name/path`: how a remote root is written in the UI. */
export function sshUri(hostName: string, path: string): string {
  return `ssh://${hostName}${path.startsWith("/") ? "" : "/"}${path}`;
}
