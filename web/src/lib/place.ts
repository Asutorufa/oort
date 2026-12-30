/**
 * The machine a folder is on, as one string (a select's value, a storage key): `""` for this
 * machine, `node:<id>` for a remote node (#322), else the id of an SSH host (#100).
 */
export type Place = string;

const NODE = "node:";

export const nodePlace = (id: string): Place => `${NODE}${id}`;
export const nodeIdOf = (p: Place): string | null => (p.startsWith(NODE) ? p.slice(NODE.length) : null);
export const sshIdOf = (p: Place): string | null => (p && !p.startsWith(NODE) ? p : null);

/** Where a Project root is. */
export const placeOfRoot = (r: { ssh_host_id?: string | null; remote_node_id?: string | null }): Place =>
  r.remote_node_id ? nodePlace(r.remote_node_id) : (r.ssh_host_id ?? "");

/** Where a session's `workspace_root` is. */
export const placeOfSession = (l: { workspace_ssh_host_id?: string | null; remote_node_id?: string | null }): Place =>
  placeOfRoot({ ssh_host_id: l.workspace_ssh_host_id, remote_node_id: l.remote_node_id });

/** `SSH` or `Node`, for a short badge; `undefined` on this machine. */
export const remoteKind = (p: Place): string | undefined => (!p ? undefined : nodeIdOf(p) ? "Node" : "SSH");

/** The fields of `POST /sessions` that say where `workspace_root` is. */
export const sessionPlace = (p: Place) => ({
  workspace_ssh_host_id: sshIdOf(p) ?? undefined,
  remote_node_id: nodeIdOf(p) ?? undefined,
});

/** The fields of a Project root; both, so that one replaces the other. */
export const rootPlace = (p: Place) => ({ ssh_host_id: sshIdOf(p), remote_node_id: nodeIdOf(p) });

/** `ssh://name/path`, `node://name/path`: how a remote folder is written in the UI. */
export function placeUri(p: Place, name: string, path: string): string {
  if (!p) return path;
  return `${nodeIdOf(p) ? "node" : "ssh"}://${name}${path.startsWith("/") ? "" : "/"}${path}`;
}
