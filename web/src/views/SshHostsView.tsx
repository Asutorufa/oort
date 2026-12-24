import { AnimatePresence } from "motion/react";
import { useCallback, useEffect, useState } from "react";
import { errorText } from "../api";
import { ssh, sshAddress, type SshConfigHost, type SshHost, type SshHostInput, type SshProbeReport, type StrictHostKey } from "../api/ssh";
import { AlertIcon, CheckIcon, CopyIcon, KeyIcon, RefreshIcon, ServerIcon, Spinner } from "../brand/Icons";
import { ConfirmModal, ErrorBar, Modal } from "../components/common";
import { useToast } from "../components/common/Toast";
import { Field } from "../components/forms";
import { AddButton, EmptyState, HeaderActions, ListItem, useAutoSelect } from "../components/settings/MasterDetail";
import { SegmentedControl } from "../components/ui";
import { navigate } from "../hooks/useHashRoute";
import { useResource } from "../hooks/useResource";
import { useSlideOnSelect } from "../hooks/useSlideOnSelect";
import { useResetOn } from "../hooks/useResetOn";
import { useT, type Key } from "../i18n";

interface Form {
  name: string;
  host: string;
  username: string;
  port: string;
  proxy_jump: string;
  identity_file: string;
  default_path: string;
  strict_host_key: StrictHostKey;
}

const blank: Form = {
  name: "",
  host: "",
  username: "",
  port: "",
  proxy_jump: "",
  identity_file: "",
  default_path: "",
  strict_host_key: "yes",
};

const toForm = (h: SshHost): Form => ({
  name: h.name,
  host: h.host,
  username: h.username ?? "",
  port: h.port ? String(h.port) : "",
  proxy_jump: h.proxy_jump ?? "",
  identity_file: h.identity_file ?? "",
  default_path: h.default_path ?? "",
  strict_host_key: h.strict_host_key,
});

const fromConfig = (c: SshConfigHost): Form => ({
  ...blank,
  name: c.alias,
  // The alias keeps every other `~/.ssh/config` option (certificates, agents, …) in effect.
  host: c.alias,
  username: c.user ?? "",
  port: c.port && c.port !== 22 ? String(c.port) : "",
  proxy_jump: c.proxy_jump ?? "",
});

function toInput(f: Form): SshHostInput {
  const port = Number.parseInt(f.port, 10);
  return {
    name: f.name.trim(),
    host: f.host.trim(),
    port: Number.isFinite(port) && port > 0 ? port : null,
    username: f.username.trim() || null,
    proxy_jump: f.proxy_jump.trim() || null,
    identity_file: f.identity_file.trim() || null,
    default_path: f.default_path.trim() || null,
    strict_host_key: f.strict_host_key,
  };
}

type Probe = { state: "running" } | { state: "done"; report: SshProbeReport } | { state: "failed"; error: string };

/** The status dot of a host: green when the last probe worked, red when it failed. */
function probeTone(p: Probe | undefined): "ok" | "error" | "pending" | "idle" {
  if (!p) return "idle";
  if (p.state === "running") return "pending";
  return p.state === "done" && p.report.ok ? "ok" : "error";
}

const ms = (n: number | undefined) => (n == null ? "—" : `${n} ms`);

function CopyCommand({ command }: { command: string }) {
  const t = useT();
  const [copied, setCopied] = useState(false);
  return (
    <div className="ssh-cmd">
      <code className="mono">{command}</code>
      <button
        type="button"
        className="btn small"
        onClick={() =>
          void navigator.clipboard?.writeText(command).then(() => {
            setCopied(true);
            window.setTimeout(() => setCopied(false), 1500);
          })
        }
      >
        {copied ? <CheckIcon size={12} /> : <CopyIcon size={12} />}
        {t(copied ? "ssh.copied" : "ssh.copy")}
      </button>
    </div>
  );
}

/** The connection probe: three tiles when it works, a diagnosis panel when it does not. */
function ProbeCard({ probe, strict, onRun }: { probe: Probe | undefined; strict: StrictHostKey; onRun: () => void }) {
  const t = useT();
  const running = probe?.state === "running";
  const head = (
    <div className="ssh-card-head">
      <div>
        <h2>{t("ssh.probe.title")}</h2>
        <p>{t("ssh.probe.desc")}</p>
      </div>
      <button type="button" className="btn small" disabled={running} onClick={onRun}>
        {running ? <Spinner size={12} /> : <RefreshIcon size={12} />}
        {t(probe ? "ssh.probe.retest" : "ssh.probe.run")}
      </button>
    </div>
  );

  if (!probe || probe.state === "running") {
    return (
      <section className="ssh-card">
        {head}
        <div className="ssh-probe-wait">{running ? t("ssh.probe.running") : t("ssh.probe.notRun")}</div>
      </section>
    );
  }
  if (probe.state === "failed") {
    return (
      <section className="ssh-card is-danger">
        {head}
        <ErrorBar error={probe.error} />
      </section>
    );
  }

  const r = probe.report;
  const err = r.error;
  if (err) {
    const title: Key =
      err.kind === "host_key_mismatch"
        ? "ssh.err.mismatch"
        : err.kind === "host_key_unknown"
          ? "ssh.err.unknown"
          : err.kind === "auth_failed"
            ? "ssh.err.auth"
            : err.kind === "unreachable"
              ? "ssh.err.unreachable"
              : "ssh.err.other";
    const body: Key =
      err.kind === "host_key_mismatch"
        ? "ssh.err.mismatchBody"
        : err.kind === "host_key_unknown"
          ? "ssh.err.unknownBody"
          : err.kind === "auth_failed"
            ? "ssh.err.authBody"
            : "ssh.err.otherBody";
    return (
      <section className={`ssh-card ${err.kind === "host_key_mismatch" ? "is-danger" : "is-warn"}`}>
        <div className="ssh-diag-head">
          <span className="ssh-diag-icon">
            {err.kind === "auth_failed" ? <KeyIcon size={16} /> : <AlertIcon size={16} />}
          </span>
          <div className="ssh-diag-text">
            <h2>{t(title)}</h2>
            <p>{t(body)}</p>
            <p className="ssh-diag-msg mono">{err.message}</p>
          </div>
        </div>
        {err.kind === "host_key_mismatch" && (
          <div className="ssh-fp">
            <div className="ssh-fp-row">
              <span className="ssh-fp-label">{t("ssh.err.expected")}</span>
              <code className="mono">{r.known_host_key ?? "—"}</code>
            </div>
            <div className="ssh-fp-row is-bad">
              <span className="ssh-fp-label">{t("ssh.err.received")}</span>
              <code className="mono">{err.received_fingerprint ?? "—"}</code>
            </div>
          </div>
        )}
        {r.hint_command && <CopyCommand command={r.hint_command} />}
        <div className="ssh-diag-foot">
          {r.resolved && <span className="ssh-muted mono">{r.resolved}</span>}
          <span className="spacer" />
          <button type="button" className="btn small" onClick={onRun}>
            <RefreshIcon size={12} />
            {t(err.kind === "auth_failed" ? "ssh.probe.retry" : "ssh.probe.retest")}
          </button>
        </div>
      </section>
    );
  }

  return (
    <section className="ssh-card">
      {head}
      <div className="ssh-tiles">
        <div className="ssh-tile">
          <span className="ssh-tile-label">{t("ssh.probe.handshake")}</span>
          <span className="ssh-tile-value ok">
            <span className="ssh-dot ok" />
            {t("ssh.probe.connected")}
          </span>
          <span className="ssh-tile-sub mono">
            {t("ssh.probe.timing", { connect: ms(r.connect_ms), rtt: ms(r.rtt_ms) })}
          </span>
          {r.os && <span className="ssh-tile-sub mono">{r.os}</span>}
        </div>
        <div className="ssh-tile">
          <span className="ssh-tile-label">{t("ssh.probe.tools")}</span>
          <div className="ssh-tools">
            {r.tools.length === 0 && <span className="ssh-muted">{t("ssh.probe.noTools")}</span>}
            {r.tools.map((tool) => (
              <span key={tool.name} className="ssh-tool" title={tool.version}>
                <span className="mono">{tool.name}</span>
                {tool.version && <span className="ssh-tool-ver mono">{tool.version}</span>}
              </span>
            ))}
          </div>
          {r.default_path_exists === false && <span className="ssh-tile-sub warn">{t("ssh.probe.pathMissing")}</span>}
        </div>
        <div className="ssh-tile">
          <span className="ssh-tile-label">{t("ssh.probe.hostKey")}</span>
          <span className="ssh-tile-value ok">
            <span className="ssh-dot ok" />
            {t("ssh.probe.verified")}
          </span>
          <span className="ssh-tile-sub mono" title={r.known_host_key}>
            {r.known_host_key ?? t("ssh.probe.keyUnknown")}
          </span>
          <span className="ssh-tile-sub">{t(strict === "yes" ? "ssh.strict.yesHint" : "ssh.strict.acceptNewHint")}</span>
        </div>
      </div>
    </section>
  );
}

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

export function SshHostsView({ selected }: { selected: string | null }) {
  const detailRef = useSlideOnSelect<HTMLElement>(selected);
  const t = useT();
  const toast = useToast();
  const list = useResource(ssh.list);
  const isNew = selected === "new";
  const current = isNew ? null : (list.data?.find((h) => h.id === selected) ?? null);
  const [form, setForm] = useState<Form>(blank);
  const [prefill, setPrefill] = useState<Form | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const [importing, setImporting] = useState(false);
  /** Last probe per host id ("new" for the unsaved draft). */
  const [probes, setProbes] = useState<Record<string, Probe>>({});

  useAutoSelect("ssh", list.data, selected);

  useResetOn([current?.id, current?.updated_at, isNew, prefill], () => {
    setForm(current ? toForm(current) : (prefill ?? blank));
    setError(null);
  });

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
  const probeKey = current ? `${current.id}@${current.updated_at}` : null;
  const [probed, setProbed] = useState<Set<string>>(() => new Set());
  useEffect(() => {
    if (!current || !probeKey || probed.has(probeKey)) return;
    setProbed((s) => new Set(s).add(probeKey));
    void runProbe(current.id, () => ssh.test(current.id));
  }, [probeKey]); // eslint-disable-line react-hooks/exhaustive-deps

  const set = <K extends keyof Form>(k: K, v: Form[K]) => setForm((f) => ({ ...f, [k]: v }));

  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      if (current) {
        await ssh.update(current.id, toInput(form));
        await list.reload();
        toast(t("ssh.saved"));
      } else {
        const created = await ssh.create(toInput(form));
        setPrefill(null);
        await list.reload();
        toast(t("ssh.created"));
        navigate("ssh", created.id);
      }
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving(false);
    }
  };

  const remove = async () => {
    setConfirm(false);
    if (!current) return;
    try {
      await ssh.remove(current.id);
      await list.reload();
      navigate("ssh");
    } catch (e) {
      setError(errorText(e));
    }
  };

  const startNew = (from: Form | null) => {
    setPrefill(from);
    setProbes((p) => {
      const { new: _, ...rest } = p;
      return rest;
    });
    navigate("ssh", "new");
  };

  const headerActions = (
    <HeaderActions>
      <button type="button" className="head-action" onClick={() => setImporting(true)}>
        {t("ssh.import")}
      </button>
      <AddButton label={t("ssh.add")} onClick={() => startNew(null)} />
    </HeaderActions>
  );

  const importModal = (
    <AnimatePresence>
      {importing && (
        <ImportModal
          key="import"
          existing={list.data ?? []}
          onClose={() => setImporting(false)}
          onPick={(c) => {
            setImporting(false);
            startNew(fromConfig(c));
          }}
        />
      )}
    </AnimatePresence>
  );

  if (list.data?.length === 0 && !isNew)
    return (
      <>
        {headerActions}
        <ErrorBar error={list.error} />
        <EmptyState icon={<ServerIcon size={20} />} title={t("ssh.emptyTitle")} action={{ label: t("ssh.add"), onClick: () => startNew(null) }}>
          {t("ssh.emptyHint")}
        </EmptyState>
        {importModal}
      </>
    );

  const probeId = current?.id ?? "new";
  const probe = probes[probeId];
  const canSave = form.name.trim() !== "" && form.host.trim() !== "";

  return (
    <div className={`master-detail ${current || isNew ? "has-selection" : ""}`}>
      {headerActions}
      <aside className="pane left">
        <ErrorBar error={list.error} />
        <ul className="md-list">
          {(list.data ?? []).map((h) => {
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

      <main ref={detailRef} className="pane detail">
        <ErrorBar error={error} onDismiss={() => setError(null)} />
        {(current || isNew) && (
          <div className="ssh-detail">
            <div className="ssh-title">
              <span className="ssh-title-icon">
                <ServerIcon size={18} />
              </span>
              <div className="ssh-title-text">
                <h2>{current ? current.name : t("ssh.new")}</h2>
                {current && <span className="ssh-muted mono">{sshAddress(current)}</span>}
              </div>
            </div>

            <ProbeCard
              probe={probe}
              strict={form.strict_host_key}
              onRun={() => void runProbe(probeId, () => (current ? ssh.test(current.id) : ssh.testDraft(toInput(form))))}
            />

            <section className="ssh-card">
              <div className="ssh-card-head">
                <div>
                  <h2>{t("ssh.config.title")}</h2>
                </div>
              </div>
              <div className="grid2">
                <Field label={t("ssh.field.name")}>
                  <input value={form.name} placeholder="gpu-box" onChange={(e) => set("name", e.target.value)} />
                </Field>
                <Field label={t("ssh.field.host")} hint={t("ssh.field.hostHint")}>
                  <input className="mono" value={form.host} placeholder="gpu-box.lan" spellCheck={false} autoCapitalize="off" onChange={(e) => set("host", e.target.value)} />
                </Field>
              </div>
              <div className="grid2">
                <Field label={t("ssh.field.username")}>
                  <input className="mono" value={form.username} placeholder={t("ssh.field.fromConfig")} spellCheck={false} autoCapitalize="off" onChange={(e) => set("username", e.target.value)} />
                </Field>
                <div className="ssh-port-jump">
                  <Field label={t("ssh.field.port")}>
                    <input className="mono" inputMode="numeric" value={form.port} placeholder="22" onChange={(e) => set("port", e.target.value.replace(/[^0-9]/g, ""))} />
                  </Field>
                  <Field label={t("ssh.field.proxyJump")}>
                    <input className="mono" value={form.proxy_jump} placeholder="bastion" spellCheck={false} autoCapitalize="off" onChange={(e) => set("proxy_jump", e.target.value)} />
                  </Field>
                </div>
              </div>
              <div className="grid2">
                <Field label={t("ssh.field.defaultPath")} hint={t("ssh.field.defaultPathHint")}>
                  <input className="mono" value={form.default_path} placeholder="/srv/train" spellCheck={false} autoCapitalize="off" onChange={(e) => set("default_path", e.target.value)} />
                </Field>
                <Field label={t("ssh.field.identityFile")} hint={t("ssh.field.identityFileHint")}>
                  <input className="mono" value={form.identity_file} placeholder="~/.ssh/id_ed25519" spellCheck={false} autoCapitalize="off" onChange={(e) => set("identity_file", e.target.value)} />
                </Field>
              </div>
              <Field label={t("ssh.field.strict")} hint={t(form.strict_host_key === "yes" ? "ssh.strict.yesHint" : "ssh.strict.acceptNewHint")}>
                <SegmentedControl<StrictHostKey>
                  size="sm"
                  ariaLabel={t("ssh.field.strict")}
                  value={form.strict_host_key}
                  onChange={(v) => set("strict_host_key", v)}
                  options={[
                    { value: "yes", label: t("ssh.strict.yes") },
                    { value: "accept-new", label: t("ssh.strict.acceptNew") },
                  ]}
                />
              </Field>
              <div className="ssh-keynote">
                <KeyIcon size={14} />
                <span>{t("ssh.keyNote")}</span>
              </div>
            </section>

            <div className="row actions">
              <button type="button" className="primary" disabled={saving || !canSave} onClick={() => void save()}>
                {current ? t("common.save") : t("common.create")}
              </button>
              {isNew && (
                <button type="button" className="ghost" disabled={saving} onClick={() => navigate("ssh")}>
                  {t("common.cancel")}
                </button>
              )}
              <span className="spacer" />
              {current && (
                <button type="button" className="danger-outline" onClick={() => setConfirm(true)}>
                  {t("ssh.remove")}
                </button>
              )}
            </div>
          </div>
        )}
      </main>
      {importModal}
      <AnimatePresence>
        {confirm && current && (
          <ConfirmModal
            key="confirm"
            title={t("ssh.removeTitle")}
            body={<p>{t("ssh.removeBody", { name: current.name })}</p>}
            cancelLabel={t("common.keep")}
            confirmLabel={t("ssh.remove")}
            onConfirm={() => void remove()}
            onClose={() => setConfirm(false)}
          />
        )}
      </AnimatePresence>
    </div>
  );
}
