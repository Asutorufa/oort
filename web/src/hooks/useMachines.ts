import { useCallback, useEffect, useMemo } from "react";
import { nodes, NODES_CHANGED, type RemoteNode } from "../api/nodes";
import { ssh, SSH_HOSTS_CHANGED, type SshHost } from "../api/ssh";
import type { T } from "../i18n";
import { nodePlace, placeUri, type Place } from "../lib/place";
import { useResource } from "./useResource";

/** A machine other than the server that folders can be on. */
export interface Machine {
  place: Place;
  name: string;
  default_path: string | null;
  ssh?: SshHost;
  node?: RemoteNode;
}

const POLL_MS = 30_000;

/** Every SSH host and remote node, and how to name them. */
export function useMachines() {
  const hostList = useResource(ssh.list);
  const nodeList = useResource(nodes.list, POLL_MS);
  const { reload: reloadHosts } = hostList;
  const { reload: reloadNodes } = nodeList;
  useEffect(() => {
    window.addEventListener(SSH_HOSTS_CHANGED, reloadHosts);
    window.addEventListener(NODES_CHANGED, reloadNodes);
    return () => {
      window.removeEventListener(SSH_HOSTS_CHANGED, reloadHosts);
      window.removeEventListener(NODES_CHANGED, reloadNodes);
    };
  }, [reloadHosts, reloadNodes]);

  const machines = useMemo<Machine[]>(
    () => [
      ...(hostList.data ?? []).map((h) => ({ place: h.id, name: h.name, default_path: h.default_path, ssh: h })),
      ...(nodeList.data ?? []).map((n) => ({ place: nodePlace(n.id), name: n.name, default_path: n.default_path, node: n })),
    ],
    [hostList.data, nodeList.data],
  );
  const find = useCallback((p: Place) => (p ? machines.find((m) => m.place === p) : undefined), [machines]);
  const name = useCallback((p: Place) => find(p)?.name ?? "?", [find]);
  const uri = useCallback((p: Place, path: string) => placeUri(p, name(p), path), [name]);
  const reload = useCallback(async () => {
    await Promise.all([reloadHosts(), reloadNodes()]);
  }, [reloadHosts, reloadNodes]);
  return { machines, find, name, uri, reload, error: hostList.error ?? nodeList.error, loaded: hostList.data !== null && nodeList.data !== null };
}

/** `linux · x86_64`. */
export const nodeSystem = (n: Pick<RemoteNode, "os" | "arch">) => [n.os, n.arch].filter(Boolean).join(" · ");

/** The one line under a machine's name in a list. */
export function machineHint(t: T, m: Machine): string {
  if (!m.node) return m.ssh?.host ?? "";
  return `${nodeSystem(m.node)} · ${t(m.node.online ? "node.online" : "node.offline")}`;
}

/** `SSH · gpu` or `Node · laptop`. */
export const machineLabel = (t: T, m: Pick<Machine, "node" | "name">) => t(m.node ? "node.badge" : "ssh.root.badge", { host: m.name });
