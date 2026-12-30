/** Remote nodes (#322): machines that run `oort-node` and connect to this server by themselves. */

import { request } from "./client";

export interface RemoteNode {
  id: string;
  name: string;
  /** False once its token was revoked: it has to be connected with a new one. */
  paired: boolean;
  os: string;
  arch: string;
  version: string;
  capabilities: string[];
  /** The only directories the node lets the server use. */
  declared_roots: string[];
  default_path: string | null;
  read_only: boolean;
  last_seen_at: string | null;
  created_at: string;
  updated_at: string;
  online: boolean;
  connected_at: string | null;
  latency_ms: number | null;
}

export interface NodeEnrollment {
  token: string;
  expires_at: string;
  server_url: string;
  command: string;
}

/** Dispatched on `window` whenever nodes are added, changed or removed here. */
export const NODES_CHANGED = "oort:nodes-changed";
const changed = () => window.dispatchEvent(new Event(NODES_CHANGED));

const at = (id: string) => `/nodes/${encodeURIComponent(id)}`;

export const nodes = {
  list: () => request<RemoteNode[]>("GET", "/nodes"),
  update: async (id: string, patch: { name?: string; default_path?: string }) => {
    const node = await request<RemoteNode>("PATCH", at(id), patch);
    changed();
    return node;
  },
  remove: async (id: string) => {
    await request<void>("DELETE", at(id));
    changed();
  },
  revoke: async (id: string) => {
    const node = await request<RemoteNode>("POST", `${at(id)}/revoke`);
    changed();
    return node;
  },
  /** With `node_id`, pairs that node again; else the command adds a machine. */
  enroll: (input: { name?: string; node_id?: string }) => request<NodeEnrollment>("POST", "/nodes/enroll", input),
};
