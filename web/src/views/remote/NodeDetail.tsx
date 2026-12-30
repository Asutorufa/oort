import { AnimatePresence } from "motion/react";
import { useState } from "react";
import { errorText } from "../../api";
import { nodes, type RemoteNode } from "../../api/nodes";
import { AlertIcon, ServerIcon } from "../../brand/Icons";
import { ConfirmModal, ErrorBar } from "../../components/common";
import { useToast } from "../../components/common/Toast";
import { Field } from "../../components/forms";
import { nodeSystem } from "../../hooks/useMachines";
import { useResetOn } from "../../hooks/useResetOn";
import { useI18n, type Key } from "../../i18n";

const CAPABILITIES: Record<string, Key> = {
  files: "node.cap.files",
  search: "node.cap.search",
  exec: "node.cap.exec",
  pty: "node.cap.pty",
  git: "node.cap.git",
  stdio_proxy: "node.cap.stdio_proxy",
};

/** One connected machine: its status, what it offers, its settings and its token. */
export function NodeDetail({
  node,
  onChanged,
  onRemoved,
  onReconnect,
}: {
  node: RemoteNode;
  onChanged: () => Promise<void>;
  onRemoved: () => Promise<void>;
  onReconnect: () => void;
}) {
  const { t, fmt } = useI18n();
  const toast = useToast();
  const [name, setName] = useState(node.name);
  const [path, setPath] = useState(node.default_path ?? "");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState<"revoke" | "remove" | null>(null);

  useResetOn([node.id, node.name, node.default_path], () => {
    setName(node.name);
    setPath(node.default_path ?? "");
    setError(null);
  });

  const run = async (action: () => Promise<unknown>, done: () => Promise<void>, message?: Key) => {
    setConfirm(null);
    setBusy(true);
    setError(null);
    try {
      await action();
      await done();
      if (message) toast(t(message));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  // The path shown may be the machine's own suggestion: only a change is stored as a setting.
  const changes = {
    ...(name.trim() !== node.name && { name: name.trim() }),
    ...(path.trim() !== (node.default_path ?? "") && { default_path: path.trim() }),
  };

  const seen = node.last_seen_at ? t("node.lastSeen", { when: fmt.relative(Date.parse(node.last_seen_at)) }) : t("node.neverSeen");
  const since = node.connected_at ? t("node.since", { when: fmt.relative(Date.parse(node.connected_at)) }) : null;

  return (
    <div className="ssh-detail">
      <ErrorBar error={error} onDismiss={() => setError(null)} />
      <div className="ssh-title">
        <span className="ssh-title-icon">
          <ServerIcon size={18} />
        </span>
        <div className="ssh-title-text">
          <h2>{node.name}</h2>
          <span className="ssh-muted mono">{nodeSystem(node)}</span>
        </div>
      </div>

      {!node.paired && (
        <section className="ssh-card is-warn">
          <div className="ssh-diag-head">
            <span className="ssh-diag-icon">
              <AlertIcon size={16} />
            </span>
            <div className="ssh-diag-text">
              <p>{t("node.unpaired")}</p>
            </div>
            <button type="button" className="btn small" onClick={onReconnect}>
              {t("node.reconnect")}
            </button>
          </div>
        </section>
      )}

      <section className="ssh-card">
        <div className="ssh-tiles">
          <div className="ssh-tile">
            <span className="ssh-tile-label">{t("node.status")}</span>
            <span className={`ssh-tile-value ${node.online ? "ok" : ""}`}>
              <span className={`ssh-dot ${node.online ? "ok" : "idle"}`} />
              {t(node.online ? "node.online" : "node.offline")}
            </span>
            <span className="ssh-tile-sub">{node.online ? since : seen}</span>
            {node.online && node.latency_ms != null && <span className="ssh-tile-sub mono">{t("node.latency", { ms: node.latency_ms })}</span>}
          </div>
          <div className="ssh-tile">
            <span className="ssh-tile-label">{t("node.system")}</span>
            <span className="ssh-tile-value mono">{nodeSystem(node)}</span>
            {node.version && <span className="ssh-tile-sub mono">{t("node.version", { version: node.version })}</span>}
          </div>
          <div className="ssh-tile">
            <span className="ssh-tile-label">{t("node.access")}</span>
            <span className="ssh-tile-value">
              {[t(node.read_only ? "node.readOnly" : "node.readWrite"), !node.read_only && !node.capabilities.includes("exec") && t("node.noExec")]
                .filter(Boolean)
                .join(" · ")}
            </span>
            <div className="ssh-tools">
              {node.capabilities.map((c) => (
                <span key={c} className="ssh-tool">
                  {CAPABILITIES[c] ? t(CAPABILITIES[c]) : c}
                </span>
              ))}
            </div>
          </div>
        </div>
        <div className="node-roots">
          <span className="field-label">{t("node.roots")}</span>
          <ul>
            {node.declared_roots.map((r) => (
              <li key={r} className="mono">
                {r}
              </li>
            ))}
          </ul>
          <span className="ssh-muted">{t("node.rootsHint")}</span>
        </div>
      </section>

      <section className="ssh-card">
        <div className="ssh-card-head">
          <div>
            <h2>{t("node.settings")}</h2>
          </div>
        </div>
        <div className="grid2">
          <Field label={t("ssh.field.name")}>
            <input value={name} onChange={(e) => setName(e.target.value)} />
          </Field>
          <Field label={t("node.defaultPath")} hint={t("node.defaultPathHint")}>
            <input className="mono" value={path} spellCheck={false} autoCapitalize="off" onChange={(e) => setPath(e.target.value)} />
          </Field>
        </div>
      </section>

      <div className="row actions">
        <button
          type="button"
          className="primary"
          disabled={busy || !name.trim() || Object.keys(changes).length === 0}
          onClick={() => void run(() => nodes.update(node.id, changes), onChanged, "node.saved")}
        >
          {t("common.save")}
        </button>
        <span className="spacer" />
        {node.paired && (
          <button type="button" className="ghost" disabled={busy} onClick={() => setConfirm("revoke")}>
            {t("node.revoke")}
          </button>
        )}
        <button type="button" className="danger-outline" disabled={busy} onClick={() => setConfirm("remove")}>
          {t("node.remove")}
        </button>
      </div>

      <AnimatePresence>
        {confirm && (
          <ConfirmModal
            key={confirm}
            title={t(confirm === "revoke" ? "node.revokeTitle" : "node.removeTitle")}
            body={<p>{t(confirm === "revoke" ? "node.revokeBody" : "node.removeBody", { name: node.name })}</p>}
            cancelLabel={t("common.keep")}
            confirmLabel={t(confirm === "revoke" ? "node.revoke" : "node.remove")}
            onConfirm={() =>
              void (confirm === "revoke" ? run(() => nodes.revoke(node.id), onChanged, "node.revoked") : run(() => nodes.remove(node.id), onRemoved))
            }
            onClose={() => setConfirm(null)}
          />
        )}
      </AnimatePresence>
    </div>
  );
}
