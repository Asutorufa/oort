import { AnimatePresence } from "motion/react";
import { useCallback, useEffect, useState } from "react";
import { errorText } from "../../api";
import type { RemoteNode } from "../../api/nodes";
import { ssh, sshAddress, type SshConfigHost, type SshHost, type SshProbeReport } from "../../api/ssh";
import { ServerIcon } from "../../brand/Icons";
import { ErrorBar, Modal } from "../../components/common";
import { AddButton, EmptyState, HeaderActions, ListItem, useAutoSelect } from "../../components/settings/MasterDetail";
import { navigate } from "../../hooks/useHashRoute";
import { nodeSystem, useMachines } from "../../hooks/useMachines";
import { useResource } from "../../hooks/useResource";
import { useT } from "../../i18n";
import { nodePlace } from "../../lib/place";
import { ConnectNodeModal } from "./ConnectNodeModal";
import { NodeDetail } from "./NodeDetail";
import { fromConfig, probeTone, SshHostDetail, type Probe, type SshForm } from "./SshHostDetail";

function ImportModal({ existing, onPick, onClose }: { existing: SshHost[]; onPick: (c: SshConfigHost) => void; onClose: () => void }) {
  const t = useT();
  const list = useResource(ssh.configHosts);
  const taken = new Set(existing.map((h) => h.host));
  return (
    <Modal title={t("ssh.import.title")} subtitle={t("ssh.import.desc")} onClose={onClose}>
      <ErrorBar error={list.error} />
      {list.loading && !list.data && <div className="ssh-muted">{t("common.loading")}</div>}
      {list.data?.length === 0 && <div className="ssh-muted">{t("ssh.import.none")}</div>}
      <ul className="ssh-import-list">
        {(list.data ?? []).map((c) => {
          const added = taken.has(c.alias);
          return (
            <li key={c.alias}>
              <button type="button" className="ssh-import-item" disabled={added} onClick={() => onPick(c)}>
                <ServerIcon size={15} />
                <span className="ssh-import-text">
                  <span className="ssh-import-name">{c.alias}</span>
                  <span className="ssh-import-sub mono">
                    {[sshAddress({ host: c.hostname ?? c.alias, username: c.user, port: c.port }), c.proxy_jump && `via ${c.proxy_jump}`]
                      .filter(Boolean)
                      .join(" · ")}
                  </span>
                </span>
                {added && <span className="ssh-muted">{t("ssh.import.added")}</span>}
              </button>
            </li>
          );
        })}
      </ul>
    </Modal>
  );
}

/** Settings → Remote hosts: machines connected with oort-node (#322) and SSH hosts (#100). */
export function RemoteHostsView({ selected }: { selected: string | null }) {
  const t = useT();
  const { machines, loaded, error, reload } = useMachines();
  const nodeList = machines.filter((m) => m.node);
  const hostList = machines.filter((m) => m.ssh);
  const isNew = selected === "new";
  const current = isNew ? undefined : machines.find((m) => m.place === selected);
  const host = current?.ssh;
  const [prefill, setPrefill] = useState<SshForm | null>(null);
  const [importing, setImporting] = useState(false);
  /** The connect dialog: for a new machine, or for one to pair again. */
  const [connecting, setConnecting] = useState<"new" | RemoteNode | null>(null);
  /** Last probe per host id ("new" for the unsaved draft). */
  const [probes, setProbes] = useState<Record<string, Probe>>({});

  useAutoSelect("ssh", loaded ? machines.map((m) => ({ id: m.place })) : null, selected);

  const runProbe = useCallback(async (key: string, run: () => Promise<SshProbeReport>) => {
    setProbes((p) => ({ ...p, [key]: { state: "running" } }));
    try {
      const report = await run();
      setProbes((p) => ({ ...p, [key]: { state: "done", report } }));
    } catch (e) {
      setProbes((p) => ({ ...p, [key]: { state: "failed", error: errorText(e) } }));
    }
  }, []);

  // Probe a saved host the first time it is opened (and again after its settings change).
  const probeKey = host ? `${host.id}@${host.updated_at}` : null;
  const [probed, setProbed] = useState<Set<string>>(() => new Set());
  useEffect(() => {
    if (!host || !probeKey || probed.has(probeKey)) return;
    setProbed((s) => new Set(s).add(probeKey));
    void runProbe(host.id, () => ssh.test(host.id));
  }, [probeKey]); // eslint-disable-line react-hooks/exhaustive-deps

  const startNew = (from: SshForm | null) => {
    setPrefill(from);
    setProbes((p) => {
      const { new: _, ...rest } = p;
      return rest;
    });
    navigate("ssh", "new");
  };

  const removed = async () => {
    await reload();
    navigate("ssh");
  };

  const headerActions = (
    <HeaderActions
      more={
        <>
          <button type="button" className="head-action" onClick={() => setImporting(true)}>
            {t("ssh.import")}
          </button>
          <button type="button" className="head-action" onClick={() => startNew(null)}>
            {t("ssh.add")}
          </button>
        </>
      }
    >
      <AddButton label={t("node.add")} onClick={() => setConnecting("new")} />
    </HeaderActions>
  );

  const modals = (
    <AnimatePresence>
      {importing && (
        <ImportModal
          key="import"
          existing={hostList.flatMap((m) => m.ssh ?? [])}
          onClose={() => setImporting(false)}
          onPick={(c) => {
            setImporting(false);
            startNew(fromConfig(c));
          }}
        />
      )}
      {connecting && (
        <ConnectNodeModal
          key="connect"
          node={connecting === "new" ? undefined : connecting}
          onClose={() => {
            setConnecting(null);
            void reload();
          }}
          onConnected={(n) => {
            setConnecting(null);
            void reload().then(() => navigate("ssh", nodePlace(n.id)));
          }}
        />
      )}
    </AnimatePresence>
  );

  if (loaded && machines.length === 0 && !isNew)
    return (
      <>
        {headerActions}
        <ErrorBar error={error} />
        <EmptyState icon={<ServerIcon size={20} />} title={t("node.emptyTitle")} action={{ label: t("node.add"), onClick: () => setConnecting("new") }}>
          {t("node.emptyHint")}
        </EmptyState>
        {modals}
      </>
    );

  return (
    <div className={`master-detail ${current || isNew ? "has-selection" : ""}`}>
      {headerActions}
      <aside className="pane left">
        <ErrorBar error={error} />
        {loaded && (
          <>
            <h3 className="node-group">{t("node.group")}</h3>
            {nodeList.length === 0 && <p className="ssh-muted node-group-empty">{t("node.groupEmpty")}</p>}
            <ul className="md-list">
              {nodeList.map(({ place, node: n }) => n && (
                <ListItem
                  key={place}
                  selected={place === selected}
                  onSelect={() => navigate("ssh", place)}
                  icon={
                    <span className="ssh-list-icon">
                      <ServerIcon size={15} />
                      <span className={`ssh-dot ${n.online ? "ok" : "idle"}`} />
                    </span>
                  }
                  iconTitle={t(n.online ? "node.online" : "node.offline")}
                  title={n.name}
                  sub={[nodeSystem(n), n.latency_ms != null ? `${n.latency_ms} ms` : null].filter(Boolean).join(" · ")}
                  mono
                />
              ))}
            </ul>
            <h3 className="node-group">{t("node.sshGroup")}</h3>
            {hostList.length === 0 && <p className="ssh-muted node-group-empty">{t("node.groupEmpty")}</p>}
          </>
        )}
        <ul className="md-list">
          {hostList.map(({ ssh: h }) => {
            if (!h) return null;
            const p = probes[h.id];
            const tone = probeTone(p);
            const latency = p?.state === "done" && p.report.ok ? (p.report.rtt_ms ?? p.report.connect_ms) : null;
            return (
              <ListItem
                key={h.id}
                selected={h.id === selected}
                onSelect={() => navigate("ssh", h.id)}
                icon={
                  <span className="ssh-list-icon">
                    <ServerIcon size={15} />
                    <span className={`ssh-dot ${tone}`} />
                  </span>
                }
                iconTitle={t(`ssh.status.${tone}`)}
                title={h.name}
                sub={[sshAddress(h), latency != null ? `${latency} ms` : null].filter(Boolean).join(" · ")}
                mono
              />
            );
          })}
        </ul>
      </aside>

      <main data-pane="" className="pane detail">
        {current?.node && (
          <NodeDetail node={current.node} onChanged={reload} onRemoved={removed} onReconnect={() => setConnecting(current.node ?? null)} />
        )}
        {(host || isNew) && (
          <SshHostDetail
            host={host ?? null}
            prefill={prefill}
            probe={probes[host?.id ?? "new"]}
            onProbe={(run) => void runProbe(host?.id ?? "new", run)}
            onSaved={async (created) => {
              setPrefill(null);
              await reload();
              if (created) navigate("ssh", created.id);
            }}
            onRemoved={removed}
          />
        )}
      </main>
      {modals}
    </div>
  );
}
