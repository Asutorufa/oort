import { AnimatePresence } from "motion/react";
import { useState } from "react";
import { errorText } from "../../api";
import { ssh, sshAddress, type SshConfigHost, type SshHost, type SshHostInput, type SshProbeReport, type StrictHostKey } from "../../api/ssh";
import { AlertIcon, KeyIcon, RefreshIcon, ServerIcon, Spinner } from "../../brand/Icons";
import { ConfirmModal, ErrorBar } from "../../components/common";
import { useToast } from "../../components/common/Toast";
import { Field } from "../../components/forms";
import { SegmentedControl } from "../../components/ui";
import { navigate } from "../../hooks/useHashRoute";
import { useResetOn } from "../../hooks/useResetOn";
import { useT, type Key } from "../../i18n";
import { CopyCommand } from "./CopyCommand";

export interface SshForm {
  name: string;
  host: string;
  username: string;
  port: string;
  proxy_jump: string;
  identity_file: string;
  default_path: string;
  strict_host_key: StrictHostKey;
}

const blank: SshForm = {
  name: "",
  host: "",
  username: "",
  port: "",
  proxy_jump: "",
  identity_file: "",
  default_path: "",
  strict_host_key: "yes",
};

const toForm = (h: SshHost): SshForm => ({
  name: h.name,
  host: h.host,
  username: h.username ?? "",
  port: h.port ? String(h.port) : "",
  proxy_jump: h.proxy_jump ?? "",
  identity_file: h.identity_file ?? "",
  default_path: h.default_path ?? "",
  strict_host_key: h.strict_host_key,
});

export const fromConfig = (c: SshConfigHost): SshForm => ({
  ...blank,
  name: c.alias,
  // The alias keeps every other `~/.ssh/config` option (certificates, agents, …) in effect.
  host: c.alias,
  username: c.user ?? "",
  port: c.port && c.port !== 22 ? String(c.port) : "",
  proxy_jump: c.proxy_jump ?? "",
});

function toInput(f: SshForm): SshHostInput {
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

export type Probe = { state: "running" } | { state: "done"; report: SshProbeReport } | { state: "failed"; error: string };

/** The status dot of a host: green when the last probe worked, red when it failed. */
export function probeTone(p: Probe | undefined): "ok" | "error" | "pending" | "idle" {
  if (!p) return "idle";
  if (p.state === "running") return "pending";
  return p.state === "done" && p.report.ok ? "ok" : "error";
}

const ms = (n: number | undefined) => (n == null ? "—" : `${n} ms`);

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

/** One SSH host's probe and settings; `host` is `null` for a new one, which starts from `prefill`. */
export function SshHostDetail({
  host: current,
  prefill,
  probe,
  onProbe,
  onSaved,
  onRemoved,
}: {
  host: SshHost | null;
  prefill: SshForm | null;
  probe: Probe | undefined;
  onProbe: (run: () => Promise<SshProbeReport>) => void;
  onSaved: (created: SshHost | null) => Promise<void>;
  onRemoved: () => Promise<void>;
}) {
  const t = useT();
  const toast = useToast();
  const [form, setForm] = useState<SshForm>(() => (current ? toForm(current) : (prefill ?? blank)));
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [confirm, setConfirm] = useState(false);

  useResetOn([current?.id, current?.updated_at, prefill], () => {
    setForm(current ? toForm(current) : (prefill ?? blank));
    setError(null);
  });

  const set = <K extends keyof SshForm>(k: K, v: SshForm[K]) => setForm((f) => ({ ...f, [k]: v }));

  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      const saved = current ? await ssh.update(current.id, toInput(form)) : await ssh.create(toInput(form));
      await onSaved(current ? null : saved);
      toast(t(current ? "ssh.saved" : "ssh.created"));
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
      await onRemoved();
    } catch (e) {
      setError(errorText(e));
    }
  };

  const canSave = form.name.trim() !== "" && form.host.trim() !== "";

  return (
    <>
      <div className="ssh-detail">
        <ErrorBar error={error} onDismiss={() => setError(null)} />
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
          onRun={() => onProbe(() => (current ? ssh.test(current.id) : ssh.testDraft(toInput(form))))}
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
          {!current && (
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
    </>
  );
}
