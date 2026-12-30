import { useCallback, useEffect, useState } from "react";
import { errorText } from "../../api";
import { nodes, NODES_CHANGED, type RemoteNode } from "../../api/nodes";
import { ssh, SSH_HOSTS_CHANGED, type SshHost } from "../../api/ssh";
import { RefreshIcon, ServerIcon, Spinner } from "../../brand/Icons";
import { useT } from "../../i18n";
import { nodeIdOf, sshIdOf, type Place } from "../../lib/place";
import { useToast } from "../common/Toast";

const POLL_MS = 30_000;

/**
 * `SSH · gpu-box · Connected` in the chat header, with Reconnect (#100). One badge per host the
 * session's workspace uses (a standalone SSH workspace, or a project's SSH roots).
 */
function SshHeaderBadge({ hostIds, compact }: { hostIds: string[]; compact: boolean }) {
  const t = useT();
  const toast = useToast();
  const [hosts, setHosts] = useState<SshHost[]>([]);
  const [connected, setConnected] = useState<Record<string, boolean>>({});
  const [busy, setBusy] = useState<string | null>(null);
  const key = [...new Set(hostIds)].sort().join(",");

  useEffect(() => {
    if (!key) return;
    const load = () => void ssh.list().then(setHosts, () => {});
    load();
    window.addEventListener(SSH_HOSTS_CHANGED, load);
    return () => window.removeEventListener(SSH_HOSTS_CHANGED, load);
  }, [key]);

  const poll = useCallback(() => {
    for (const id of key.split(",").filter(Boolean)) {
      ssh.status(id).then(
        (s) => setConnected((c) => ({ ...c, [id]: s.connected })),
        () => setConnected((c) => ({ ...c, [id]: false })),
      );
    }
  }, [key]);
  useEffect(() => {
    if (!key) return;
    poll();
    const timer = window.setInterval(poll, POLL_MS);
    return () => window.clearInterval(timer);
  }, [key, poll]);

  if (!key) return null;
  const ids = key.split(",");

  const reconnect = async (h: SshHost) => {
    setBusy(h.id);
    try {
      const r = await ssh.reconnect(h.id);
      if (r.ok) toast(t("ssh.chat.reconnected", { host: h.name }));
      else toast(t("ssh.chat.reconnectFailed", { host: h.name, error: r.error?.message ?? "" }), "error");
    } catch (e) {
      toast(t("ssh.chat.reconnectFailed", { host: h.name, error: errorText(e) }), "error");
    } finally {
      setBusy(null);
      poll();
    }
  };

  return (
    <>
      {ids.map((id) => {
        const h = hosts.find((x) => x.id === id);
        if (!h) return null;
        const on = connected[id] ?? false;
        const state = t(on ? "ssh.chat.connected" : "ssh.chat.idle");
        return (
          <span key={id} className="ssh-head-badge" title={`ssh://${h.host} · ${state}`}>
            <ServerIcon size={12} />
            <span>{t("ssh.root.badge", { host: h.name })}</span>
            <span className={`ssh-dot ${on ? "ok" : "idle"}`} role="img" aria-label={state} />
            {!compact && <span className="ssh-head-state">{state}</span>}
            <button type="button" disabled={busy === id} onClick={() => void reconnect(h)} title={t("ssh.chat.reconnect")} aria-label={t("ssh.chat.reconnect")}>
              {busy === id ? <Spinner size={11} /> : <RefreshIcon size={11} />}
              {!compact && t("ssh.chat.reconnect")}
            </button>
          </span>
        );
      })}
    </>
  );
}

/** `Node · laptop · Online` (#322). A node connects by itself, so there is nothing to press. */
function NodeHeaderBadge({ nodeIds, compact }: { nodeIds: string[]; compact: boolean }) {
  const t = useT();
  const [list, setList] = useState<RemoteNode[]>([]);
  useEffect(() => {
    const load = () => void nodes.list().then(setList, () => {});
    load();
    window.addEventListener(NODES_CHANGED, load);
    const timer = window.setInterval(load, POLL_MS);
    return () => {
      window.removeEventListener(NODES_CHANGED, load);
      window.clearInterval(timer);
    };
  }, []);
  return (
    <>
      {list
        .filter((n) => nodeIds.includes(n.id))
        .map((n) => {
          const state = t(n.online ? "node.online" : "node.offline");
          return (
            <span key={n.id} className="ssh-head-badge is-node" title={`node://${n.name} · ${state}`}>
              <ServerIcon size={12} />
              <span>{t("node.badge", { host: n.name })}</span>
              <span className={`ssh-dot ${n.online ? "ok" : "idle"}`} role="img" aria-label={state} />
              {!compact && <span className="ssh-head-state">{state}</span>}
            </span>
          );
        })}
    </>
  );
}

/** A badge for every other machine the session works on. */
export function RemoteHeaderBadge({ places, compact = false }: { places: Place[]; compact?: boolean }) {
  const nodeIds = places.flatMap((p) => nodeIdOf(p) ?? []);
  return (
    <>
      <SshHeaderBadge compact={compact} hostIds={places.flatMap((p) => sshIdOf(p) ?? [])} />
      {nodeIds.length > 0 && <NodeHeaderBadge compact={compact} nodeIds={nodeIds} />}
    </>
  );
}
