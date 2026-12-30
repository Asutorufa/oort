import { AnimatePresence } from "motion/react";
import { useCallback, useEffect, useState } from "react";
import { errorText, mcpServers } from "../api";
import {
  acp,
  capabilityBadges,
  CODEX_APP_SERVER_PRESET,
  DEFAULT_OPTIONS,
  transportLabel,
  type AcpAgent,
  type AcpAgentInput,
  type AcpOptions,
  type AcpPreset,
  type AcpProbe,
  type AcpTransport,
  type ExternalAgentProtocol,
  type ForwardMcp,
  type PermissionPolicy,
} from "../api/acp";
import { protocolBadgeLabel } from "../lib/sessionGoal";
import { BotIcon, CheckIcon, PlayIcon, PlusIcon, RefreshIcon, Spinner, TrashIcon } from "../brand/Icons";
import { AcpSessionsDialog } from "../components/chat/AcpSessionsDialog";
import { ConfirmModal, ErrorBar, Modal } from "../components/common";
import { useToast } from "../components/common/Toast";
import { Field, LinesEditor, Toggle } from "../components/forms";
import { AcpAuthCard, AcpClientCapsCard, AcpSessionsButton } from "../components/settings/AcpPhase3Cards";
import { AddButton, EmptyState, HeaderActions, MasterList, SplitView, useAutoSelect } from "../components/settings/MasterDetail";
import { Checkbox, EntityPicker, SegmentedControl, Select } from "../components/ui";
import { useMediaQuery } from "../hooks/useQuoteSelection";
import { navigate } from "../hooks/useHashRoute";
import { machineHint, machineLabel, useMachines } from "../hooks/useMachines";
import { useResource } from "../hooks/useResource";
import { useResetOn } from "../hooks/useResetOn";
import { useI18n, useT } from "../i18n";
import { nodeIdOf, placeOfRoot, sshIdOf, type Place } from "../lib/place";

/** `machine`: a command on an SSH host or a remote node. */
type Kind = "stdio" | "machine" | "remote";

/** Everything the form edits; the transport fields of the other kinds are kept while switching. */
interface Form {
  name: string;
  enabled: boolean;
  kind: Kind;
  command: string;
  args: string[];
  env: Record<string, string>;
  inherit_env: boolean;
  cwd_override: string;
  place: Place;
  remote_proto: "http" | "ws";
  url: string;
  headers: Record<string, string>;
  tls_insecure_skip_verify: boolean;
  options: AcpOptions;
}

const blank: Form = {
  name: "",
  enabled: true,
  kind: "stdio",
  command: "",
  args: [],
  env: {},
  inherit_env: true,
  cwd_override: "",
  place: "",
  remote_proto: "http",
  url: "",
  headers: {},
  tls_insecure_skip_verify: false,
  options: DEFAULT_OPTIONS,
};

function toForm(name: string, enabled: boolean, t: AcpTransport, options: Partial<AcpOptions> = {}): Form {
  const f: Form = { ...blank, name, enabled, options: { ...DEFAULT_OPTIONS, ...options } };
  switch (t.type) {
    case "stdio":
      return { ...f, kind: "stdio", command: t.command, args: t.args ?? [], env: t.env ?? {}, inherit_env: t.inherit_env ?? true, cwd_override: t.cwd_override ?? "" };
    case "ssh":
    case "node":
      return { ...f, kind: "machine", place: placeOfRoot(t), command: t.command, args: t.args ?? [], env: t.env ?? {}, cwd_override: t.cwd_override ?? "" };
    default:
      return { ...f, kind: "remote", remote_proto: t.type, url: t.url, headers: t.headers ?? {}, tls_insecure_skip_verify: !!t.tls_insecure_skip_verify };
  }
}

const machine = (p: Place) => {
  const node = nodeIdOf(p);
  return node ? { type: "node" as const, remote_node_id: node } : { type: "ssh" as const, ssh_host_id: p };
};

function toInput(f: Form): AcpAgentInput {
  const cwd = f.cwd_override.trim() || null;
  const transport: AcpTransport =
    f.kind === "stdio"
      ? { type: "stdio", command: f.command.trim(), args: f.args, env: f.env, inherit_env: f.inherit_env, cwd_override: cwd }
      : f.kind === "machine"
        ? { ...machine(f.place), command: f.command.trim(), args: f.args, env: f.env, cwd_override: cwd }
        : { type: f.remote_proto, url: f.url.trim(), headers: f.headers, tls_insecure_skip_verify: f.tls_insecure_skip_verify };
  const sandbox = f.kind === "stdio" ? (f.options.sandbox_driver ?? null) : null;
  return { name: f.name.trim(), enabled: f.enabled, transport, options: { ...f.options, sandbox_driver: sandbox } };
}

type Probe = { state: "running" } | { state: "done"; report: AcpProbe } | { state: "failed"; error: string };

const isReference = (v: string) => /^env:[A-Za-z_]\w*$/.test(v.trim()) || v.includes("${");
const SENSITIVE = /key|token|secret|password|auth|credential|cookie|session/i;

/** Key/value section with header "+ Add" button and masked / plain / reference tags. */
function SecretRows({
  title,
  hint,
  value,
  onChange,
  addLabel,
  allSecret,
}: {
  title: string;
  hint: string;
  value: Record<string, string>;
  onChange: (v: Record<string, string>) => void;
  addLabel: string;
  allSecret?: boolean;
}) {
  const t = useT();
  const [rows, setRows] = useState(() => Object.entries(value));
  useEffect(() => setRows(Object.entries(value)), [value]); // eslint-disable-line react-hooks/exhaustive-deps
  const commit = (next: [string, string][]) => {
    setRows(next);
    onChange(Object.fromEntries(next.filter(([k]) => k.trim()).map(([k, v]) => [k.trim(), v])));
  };
  return (
    <section className="acp-section">
      <div className="acp-section-head">
        <div className="acp-section-title">
          <h2>{title}</h2>
          <p>{hint}</p>
        </div>
        <button type="button" className="btn small" onClick={() => setRows([...rows, ["", ""]])}>
          <PlusIcon size={13} />
          {addLabel}
        </button>
      </div>
      {rows.length > 0 && (
        <div className="acp-kv">
          {rows.map(([k, v], i) => {
            const secret = allSecret || SENSITIVE.test(k);
            const tag = isReference(v) ? "reference" : secret ? "masked" : "plain";
            return (
              <div className="acp-kv-row" key={i}>
                <input className="mono" value={k} placeholder={t("acp.kv.key")} spellCheck={false} autoCapitalize="off" onChange={(e) => commit(rows.map((r, j) => (j === i ? [e.target.value, r[1]] : r)))} />
                <input
                  className="mono"
                  type={secret && !isReference(v) ? "password" : "text"}
                  autoComplete="off"
                  value={v}
                  placeholder="${VAR}"
                  spellCheck={false}
                  onChange={(e) => commit(rows.map((r, j) => (j === i ? [r[0], e.target.value] : r)))}
                />
                <span className={`acp-tag ${tag}`}>{t(`acp.kv.${tag}`)}</span>
                <button type="button" className="btn ghost icon" aria-label={t("common.delete")} title={t("common.delete")} onClick={() => commit(rows.filter((_, j) => j !== i))}>
                  <TrashIcon size={14} />
                </button>
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}

function CapabilitiesCard({ probe, onRun }: { probe: Probe | undefined; onRun: () => void }) {
  const { t, fmt } = useI18n();
  const running = probe?.state === "running";
  const report = probe?.state === "done" ? probe.report : null;
  const failed = probe?.state === "failed" ? probe.error : report && !report.ok ? report.error : null;
  return (
    <section className={`acp-section ${failed ? "is-warn" : ""}`}>
      <div className="acp-section-head">
        <div>
          <h2>{t("acp.caps.title")}</h2>
          {report?.ok && <p className="mono">{t("acp.caps.protocol", { version: report.protocol_version, ms: report.latency_ms })}</p>}
        </div>
        <button type="button" className="btn small" disabled={running} onClick={onRun}>
          {running ? <Spinner size={12} /> : probe ? <RefreshIcon size={12} /> : <PlayIcon size={12} />}
          {t(probe ? "acp.retest" : "acp.test")}
        </button>
      </div>
      {!probe && <div className="ssh-probe-wait">{t("acp.caps.notRun")}</div>}
      {running && <div className="ssh-probe-wait">{t("acp.testing")}</div>}
      {report?.ok && (
        <>
          {report.agent_info && (
            <div className="ssh-muted mono">
              {report.agent_info.title ?? report.agent_info.name} {report.agent_info.version}
            </div>
          )}
          <div className="acp-badges">
            {capabilityBadges(report).map((b) => (
              <span key={b} className="acp-cap on">
                {b}
              </span>
            ))}
            {report.modes.map((m) => (
              <span key={m.id} className="acp-cap">
                {m.name}
              </span>
            ))}
          </div>
          <span className="ssh-muted">{t("acp.caps.testedAt", { when: fmt.relative(Date.parse(report.tested_at)) })}</span>
        </>
      )}
      {failed && (
        <>
          <div className="ssh-diag-text">
            <h2>{report?.ok ? t("common.error") : t("acp.caps.failed")}</h2>
            <p className="ssh-diag-msg mono">{failed}</p>
          </div>
          {report?.stderr && report.stderr.length > 0 && (
            <details className="acp-stderr">
              <summary>{t("acp.caps.stderr")}</summary>
              <pre className="mono">{report.stderr.join("\n")}</pre>
            </details>
          )}
        </>
      )}
    </section>
  );
}

function ImportModal({ onClose, onDone }: { onClose: () => void; onDone: () => void }) {
  const t = useT();
  const toast = useToast();
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const run = async () => {
    setError(null);
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch (e) {
      setError((e as Error).message);
      return;
    }
    setBusy(true);
    try {
      const r = await acp.import(parsed as Record<string, unknown>);
      toast(t("acp.imported", { created: r.created.length, updated: r.updated.length }));
      onDone();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal title={t("acp.import.title")} subtitle={t("acp.import.desc")} onClose={onClose}>
      <ErrorBar error={error} onDismiss={() => setError(null)} />
      <textarea
        className="mono acp-import"
        rows={14}
        spellCheck={false}
        value={text}
        placeholder={'{\n  "codex": {\n    "name": "Codex",\n    "transport": { "type": "stdio", "command": "codex-acp", "env": { "OPENAI_API_KEY": "${OPENAI_API_KEY}" } }\n  }\n}'}
        onChange={(e) => setText(e.target.value)}
      />
      <div className="row actions">
        <span className="spacer" />
        <button type="button" className="ghost" onClick={onClose}>
          {t("common.cancel")}
        </button>
        <button type="button" className="primary" disabled={busy || !text.trim()} onClick={() => void run()}>
          {t("acp.import.run")}
        </button>
      </div>
    </Modal>
  );
}

export function AcpAgentsView({ selected }: { selected: string | null }) {
  const t = useT();
  const toast = useToast();
  const list = useResource(acp.list);
  const presets = useResource(acp.presets);
  const { machines, name: machineName } = useMachines();
  const servers = useResource(mcpServers.list);
  const isNew = selected === "new";
  const current = isNew ? null : (list.data?.find((a) => a.id === selected) ?? null);
  const [form, setForm] = useState<Form>(blank);
  const narrow = useMediaQuery("(max-width: 640px)");
  const [prefill, setPrefill] = useState<Form | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const [importing, setImporting] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  const [probes, setProbes] = useState<Record<string, Probe>>({});

  useAutoSelect("acp", list.data, selected);

  useResetOn([current?.id, current?.updated_at, isNew, prefill], () => {
    setForm(current ? toForm(current.name, current.enabled, current.transport, current.options) : (prefill ?? blank));
    setError(null);
  });

  // A saved agent shows what its last test found until it is tested again.
  const stored = (a: AcpAgent | null): Probe | undefined => (a?.probe ? { state: "done", report: a.probe } : undefined);

  const runProbe = useCallback(async (key: string, run: () => Promise<AcpProbe>) => {
    setProbes((p) => ({ ...p, [key]: { state: "running" } }));
    try {
      const report = await run();
      setProbes((p) => ({ ...p, [key]: { state: "done", report } }));
    } catch (e) {
      setProbes((p) => ({ ...p, [key]: { state: "failed", error: errorText(e) } }));
    }
  }, []);

  const set = <K extends keyof Form>(k: K, v: Form[K]) => setForm((f) => ({ ...f, [k]: v }));
  const setOpt = <K extends keyof AcpOptions>(k: K, v: AcpOptions[K]) => setForm((f) => ({ ...f, options: { ...f.options, [k]: v } }));

  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      if (current) {
        await acp.update(current.id, toInput(form));
        await list.reload();
        toast(t("acp.saved"));
      } else {
        const created = await acp.create(toInput(form));
        setPrefill(null);
        await list.reload();
        toast(t("acp.created"));
        navigate("acp", created.id);
        void runProbe(created.id, () => acp.test(created.id));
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
      await acp.remove(current.id);
      await list.reload();
      navigate("acp");
    } catch (e) {
      setError(errorText(e));
    }
  };

  const startNew = (from: Form | null) => {
    setPrefill(from);
    setProbes((p) => {
      const next = { ...p };
      delete next.new;
      return next;
    });
    navigate("acp", "new");
  };
  const fromPreset = (p: AcpPreset) => startNew(toForm(p.agent.name, true, p.agent.transport, p.agent.options));

  const headerActions = (
    <HeaderActions
      more={
        <button type="button" className="head-action" onClick={() => setImporting(true)}>
          {t("acp.import")}
        </button>
      }
    >
      <AddButton label={t("acp.add")} onClick={() => startNew(null)} />
    </HeaderActions>
  );

  const allPresets = (() => {
    const serverPresets = presets.data ?? [];
    const hasCodexAppServer = serverPresets.some(
      (p) => p.id === "codex-app-server" || p.agent.options?.protocol === "codex_app_server",
    );
    return hasCodexAppServer ? serverPresets : [...serverPresets, CODEX_APP_SERVER_PRESET];
  })();

  const presetRow = narrow ? (
    <EntityPicker
      label={t("acp.presets")}
      placeholder={t("acp.presets")}
      value={null}
      count={false}
      onPick={(id) => {
        const p = allPresets.find((x) => x.id === id);
        if (p) fromPreset(p);
      }}
      items={allPresets.map((p) => ({ value: p.id, label: p.name, description: p.description, icon: <PlusIcon size={14} /> }))}
      action={{ label: t("acp.presetCustom"), icon: <PlusIcon size={14} />, onClick: () => startNew(null) }}
    />
  ) : (
    <div className="acp-presets">
      <span className="acp-presets-label">{t("acp.presets")}</span>
      {allPresets.map((p) => (
        <button
          key={p.id}
          type="button"
          className={`acp-preset ${p.id === "codex-app-server" || p.agent.options?.protocol === "codex_app_server" ? "featured" : ""}`}
          title={p.description}
          onClick={() => fromPreset(p)}
        >
          <PlusIcon size={12} />
          {p.name}
        </button>
      ))}
      <button type="button" className="acp-preset subtle" onClick={() => startNew(null)}>
        <PlusIcon size={12} />
        {t("acp.presetCustom")}
      </button>
    </div>
  );

  const modals = (
    <>
      <AnimatePresence>
        {browsing && current && <AcpSessionsDialog key="sessions" agentId={current.id} agentName={current.name} onClose={() => setBrowsing(false)} />}
      </AnimatePresence>
      <AnimatePresence>
        {importing && (
          <ImportModal
            key="import"
            onClose={() => setImporting(false)}
            onDone={() => {
              setImporting(false);
              void list.reload();
            }}
          />
        )}
      </AnimatePresence>
      <AnimatePresence>
        {confirm && current && (
          <ConfirmModal
            key="confirm"
            title={t("acp.removeTitle")}
            body={<p>{t("acp.removeBody", { name: current.name })}</p>}
            cancelLabel={t("common.keep")}
            confirmLabel={t("acp.remove")}
            onConfirm={() => void remove()}
            onClose={() => setConfirm(false)}
          />
        )}
      </AnimatePresence>
    </>
  );

  if (list.data?.length === 0 && !isNew)
    return (
      <>
        {headerActions}
        <ErrorBar error={list.error} />
        <div className="acp-empty-wrap">
          {presetRow}
          <EmptyState icon={<BotIcon size={20} />} title={t("acp.emptyTitle")} action={{ label: t("acp.add"), onClick: () => startNew(null) }}>
            {t("acp.emptyHint")}
          </EmptyState>
        </div>
        {modals}
      </>
    );

  const probeId = current?.id ?? "new";
  const probe = probes[probeId] ?? stored(current);
  const valid = form.name.trim() !== "" && (form.kind === "remote" ? form.url.trim() !== "" : form.command.trim() !== "") && (form.kind !== "machine" || form.place !== "");
  const modes = probe?.state === "done" ? probe.report.modes : [];
  const modelOption = probe?.state === "done" ? probe.report.config_options?.find((o) => o.category === "model" && o.type === "select") : undefined;
  const models = modelOption?.type === "select" ? modelOption.options : [];
  const thoughtOption =
    probe?.state === "done"
      ? probe.report.config_options?.find((o) => o.type === "select" && (o.category === "thought_level" || o.id === "thought_level" || o.id === "reasoning_effort"))
      : undefined;
  const thoughtLevels = thoughtOption?.type === "select" ? thoughtOption.options : [];

  return (
    <>
      {headerActions}
      <SplitView
        list={
          <>
            <ErrorBar error={list.error} />
            <MasterList
              label={t("nav.acp")}
              selected={selected}
              onSelect={(id) => navigate("acp", id)}
              items={(list.data ?? []).map((a) => {
                const p = probes[a.id] ?? stored(a);
                const tone = !p ? "idle" : p.state === "running" ? "pending" : p.state === "done" && p.report.ok ? "ok" : "error";
                const protocol = protocolBadgeLabel(a.options.protocol);
                const where = a.transport.type === "ssh" || a.transport.type === "node" ? `${a.transport.type} · ${machineName(placeOfRoot(a.transport))}` : transportLabel(a.transport);
                return {
                  id: a.id,
                  icon: (
                    <span className="ssh-list-icon">
                      <BotIcon size={15} />
                      <span className={`ssh-dot ${tone}`} />
                    </span>
                  ),
                  title: a.name,
                  tag: protocol,
                  sub: where,
                  subNode: (
                    <span className="acp-sub-with-proto">
                      <span className={`acp-proto-pill ${a.options.protocol === "codex_app_server" ? "codex" : "acp"}`}>{protocol}</span>
                      <span className="ellipsis">{where}</span>
                    </span>
                  ),
                  mono: true,
                  off: a.enabled ? undefined : t("common.disabled"),
                };
              })}
            />
          </>
        }
      >
        <ErrorBar error={error} onDismiss={() => setError(null)} />
        {(current || isNew) && (
          <div className="ssh-detail">
            {presetRow}
            <div className="acp-detail-card">
              <section className="acp-section acp-identity">
                <span className="ssh-title-icon">
                  <BotIcon size={18} />
                </span>
                <div className="ssh-title-text">
                  <div className="acp-title-row">
                    <h2>{current ? current.name : t("acp.new")}</h2>
                    <span className={`acp-proto-pill ${form.options.protocol === "codex_app_server" ? "codex" : "acp"}`}>
                      {protocolBadgeLabel(form.options.protocol)}
                    </span>
                  </div>
                  {current && (
                    <span className="ssh-muted mono acp-id-chip" title={current.id}>
                      {current.id}
                    </span>
                  )}
                </div>
                <span className="spacer" />
                <div className="acp-identity-actions">
                  {current && <AcpSessionsButton probe={probe?.state === "done" ? probe.report : null} onOpen={() => setBrowsing(true)} />}
                  <button
                    type="button"
                    className="btn small"
                    disabled={probe?.state === "running" || !valid}
                    onClick={() => void runProbe(probeId, () => (current ? acp.testDraft(toInput(form), current.id) : acp.testDraft(toInput(form))))}
                  >
                    {probe?.state === "running" ? <Spinner size={12} /> : <PlayIcon size={12} />}
                    {t("acp.test")}
                  </button>
                </div>
              </section>

              <CapabilitiesCard probe={probe} onRun={() => void runProbe(probeId, () => (current ? acp.test(current.id) : acp.testDraft(toInput(form))))} />
              {current && (
                <AcpAuthCard
                  className="acp-section"
                  agent={current}
                  probe={probe?.state === "done" ? probe.report : null}
                  onProbe={(report) => setProbes((p) => ({ ...p, [current.id]: { state: "done", report } }))}
                />
              )}

              <section className="acp-section">
                <div className="acp-section-head">
                  <div className="acp-section-title">
                    <h2>{t("acp.transport.title")}</h2>
                  </div>
                </div>
                <div className="acp-name-row">
                  <Field label={t("acp.field.name")}>
                    <input value={form.name} placeholder="Claude Code" onChange={(e) => set("name", e.target.value)} />
                  </Field>
                  <div className="acp-inline-pill">
                    <Toggle checked={form.enabled} onChange={(v) => set("enabled", v)} label={t("acp.enabled")} />
                  </div>
                </div>
                <div className="acp-seg-grid">
                  <div className="acp-recessed-box">
                    <div className="acp-seg-head">
                      <span className="acp-seg-label">{t("acp.protocol.label")}</span>
                      <SegmentedControl<ExternalAgentProtocol>
                        size="sm"
                        ariaLabel={t("acp.protocol.label")}
                        value={form.options.protocol ?? "acp"}
                        onChange={(nextProto) => {
                          setForm((f) => {
                            const nextOpts: AcpOptions = { ...f.options, protocol: nextProto };
                            if (nextProto === "codex_app_server" && !f.command.trim() && f.args.length === 0) {
                              return {
                                ...f,
                                kind: "stdio",
                                command: "codex",
                                args: ["app-server", "--listen", "stdio://"],
                                options: nextOpts,
                              };
                            }
                            return { ...f, options: nextOpts };
                          });
                        }}
                        options={[
                          { value: "acp", label: t("acp.protocol.acp") },
                          { value: "codex_app_server", label: t("acp.protocol.codexAppServer") },
                        ]}
                      />
                    </div>
                    <p className="acp-recessed-hint">
                      {t(form.options.protocol === "codex_app_server" ? "acp.protocol.codexHint" : "acp.protocol.acpHint")}
                    </p>
                  </div>
                  <div className="acp-recessed-box">
                    <div className="acp-seg-head">
                      <span className="acp-seg-label">{t("acp.transport.title")}</span>
                      <SegmentedControl<Kind>
                        size="sm"
                        ariaLabel={t("acp.transport.title")}
                        value={form.kind}
                        onChange={(v) => set("kind", v)}
                        options={[
                          { value: "stdio", label: t("acp.transport.stdio") },
                          { value: "machine", label: t("node.root.remote") },
                          { value: "remote", label: t("acp.transport.http") },
                        ]}
                      />
                    </div>
                  </div>
                </div>
                <div className="acp-recessed-panel">
                  {form.kind === "stdio" && (
                    <>
                      <div className="acp-grid3">
                        <Field label={t("acp.field.command")}>
                          <input className="mono" value={form.command} placeholder="npx" spellCheck={false} autoCapitalize="off" onChange={(e) => set("command", e.target.value)} />
                        </Field>
                        <Field label={t("acp.field.cwd")} hint={t("acp.field.cwdHint")}>
                          <input className="mono" value={form.cwd_override} placeholder="~/repos" spellCheck={false} autoCapitalize="off" onChange={(e) => set("cwd_override", e.target.value)} />
                        </Field>
                        <Field label={t("acp.field.sandbox")}>
                          <Select<string>
                            value={form.options.sandbox_driver ?? "none"}
                            onChange={(v) => setOpt("sandbox_driver", v === "none" ? null : v)}
                            options={[
                              { value: "none", label: t("acp.field.sandboxNone") },
                              { value: "auto", label: "auto" },
                              { value: "seatbelt", label: "seatbelt" },
                              { value: "bwrap", label: "bubblewrap" },
                              { value: "srt", label: "srt" },
                              { value: "docker", label: "docker" },
                            ]}
                          />
                        </Field>
                      </div>
                      <Field label={t("acp.field.args")} hint={t("acp.field.argsHint")}>
                        <LinesEditor key={current?.id} value={form.args} onChange={(v) => set("args", v)} placeholder={"-y\n@agentclientprotocol/claude-agent-acp"} />
                      </Field>
                      <div className="acp-checkbox-pill">
                        <Checkbox checked={form.inherit_env} onChange={(v) => set("inherit_env", v)} label={t("acp.field.inheritEnv")} />
                      </div>
                    </>
                  )}
                  {form.kind === "machine" && (
                    <>
                      <div className="grid2">
                        <Field label={t("node.root.remote")}>
                          <Select<string>
                            value={form.place || null}
                            placeholder={t("node.root.pick")}
                            onChange={(v) => set("place", v)}
                            options={machines.map((m) => ({ value: m.place, label: machineLabel(t, m), description: machineHint(t, m) }))}
                          />
                        </Field>
                        <Field label={t("acp.field.remoteCommand")}>
                          <input className="mono" value={form.command} placeholder="codex-acp" spellCheck={false} autoCapitalize="off" onChange={(e) => set("command", e.target.value)} />
                        </Field>
                      </div>
                      <Field label={t("acp.field.cwd")} hint={t("acp.field.cwdHint")}>
                        <input className="mono" value={form.cwd_override} placeholder="~/repos" spellCheck={false} autoCapitalize="off" onChange={(e) => set("cwd_override", e.target.value)} />
                      </Field>
                      <Field label={t("acp.field.args")} hint={t("acp.field.argsHint")}>
                        <LinesEditor key={current?.id} value={form.args} onChange={(v) => set("args", v)} placeholder={"-y\n@agentclientprotocol/claude-agent-acp"} />
                      </Field>
                    </>
                  )}
                  {form.kind === "remote" && (
                    <>
                      <div className="grid2">
                        <Field label={t("acp.field.url")}>
                          <input
                            className="mono"
                            value={form.url}
                            placeholder={form.remote_proto === "ws" ? "ws://127.0.0.1:8787/acp" : "https://acp.lan.local:8787/rpc"}
                            spellCheck={false}
                            autoCapitalize="off"
                            onChange={(e) => {
                              const url = e.target.value;
                              setForm((f) => ({ ...f, url, remote_proto: /^wss?:/i.test(url) ? "ws" : /^https?:/i.test(url) ? "http" : f.remote_proto }));
                            }}
                          />
                        </Field>
                        <Field label={t("acp.field.protocol")}>
                          <SegmentedControl<"http" | "ws">
                            size="sm"
                            ariaLabel={t("acp.field.protocol")}
                            value={form.remote_proto}
                            onChange={(v) => set("remote_proto", v)}
                            options={[
                              { value: "http", label: "Streamable HTTP" },
                              { value: "ws", label: "WebSocket" },
                            ]}
                          />
                        </Field>
                      </div>
                      <Field label={t("acp.field.tls")}>
                        <SegmentedControl<"verify" | "skip">
                          size="sm"
                          ariaLabel={t("acp.field.tls")}
                          value={form.tls_insecure_skip_verify ? "skip" : "verify"}
                          onChange={(v) => set("tls_insecure_skip_verify", v === "skip")}
                          options={[
                            { value: "verify", label: t("acp.tls.verify") },
                            { value: "skip", label: t("acp.tls.skip") },
                          ]}
                        />
                      </Field>
                    </>
                  )}
                </div>
              </section>

              {form.kind === "remote" ? (
                <SecretRows
                  key={current?.id}
                  title={t("acp.headers.title")}
                  hint={t("acp.env.hint")}
                  value={form.headers}
                  onChange={(v) => set("headers", v)}
                  addLabel={t("acp.kv.addHeader")}
                  allSecret
                />
              ) : (
                <SecretRows
                  key={current?.id}
                  title={t("acp.env.title")}
                  hint={t("acp.env.hint")}
                  value={form.env}
                  onChange={(v) => set("env", v)}
                  addLabel={t("acp.kv.add")}
                />
              )}

            <AcpClientCapsCard className="acp-section" options={form.options} setOpt={setOpt} ssh={form.kind === "machine" && !!sshIdOf(form.place)} probe={probe?.state === "done" ? probe.report : null} />

            <section className="acp-section">
              <div className="acp-section-head">
                <div>
                  <h2>{t("acp.defaults.title")}</h2>
                </div>
              </div>
              <div className="acp-grid3">
                <Field label={t("acp.field.defaultMode")} hint={t("acp.field.defaultModeHint")}>
                  {modes.length > 0 ? (
                    <Select<string>
                      value={form.options.default_mode ?? ""}
                      onChange={(v) => setOpt("default_mode", v || null)}
                      options={[{ value: "", label: t("common.none") }, ...modes.map((m) => ({ value: m.id, label: `${m.name} (${m.id})` }))]}
                    />
                  ) : (
                    <input className="mono" value={form.options.default_mode ?? ""} placeholder="default" onChange={(e) => setOpt("default_mode", e.target.value || null)} />
                  )}
                </Field>
                <Field label={t("acp.field.defaultModel")} hint={t("acp.field.defaultModelHint")}>
                  {models.length > 0 ? (
                    <Select<string>
                      value={form.options.default_model ?? ""}
                      onChange={(v) => setOpt("default_model", v || null)}
                      options={[{ value: "", label: t("common.none") }, ...models.map((m) => ({ value: m.value, label: `${m.name} (${m.value})` }))]}
                    />
                  ) : (
                    <input className="mono" value={form.options.default_model ?? ""} placeholder={t("common.none")} onChange={(e) => setOpt("default_model", e.target.value || null)} />
                  )}
                </Field>
                <Field label={t("acp.field.defaultThoughtLevel")} hint={t("acp.field.defaultThoughtLevelHint")}>
                  {thoughtLevels.length > 0 ? (
                    <Select<string>
                      value={form.options.default_thought_level ?? ""}
                      onChange={(v) => setOpt("default_thought_level", v || null)}
                      options={[{ value: "", label: t("common.none") }, ...thoughtLevels.map((l) => ({ value: l.value, label: `${l.name} (${l.value})` }))]}
                    />
                  ) : (
                    <input className="mono" value={form.options.default_thought_level ?? ""} placeholder={t("common.none")} onChange={(e) => setOpt("default_thought_level", e.target.value || null)} />
                  )}
                </Field>
                <Field label={t("acp.field.permission")}>
                  <Select<PermissionPolicy>
                    value={form.options.permission_policy}
                    onChange={(v) => setOpt("permission_policy", v)}
                    options={[
                      { value: "ask", label: t("acp.permission.ask") },
                      { value: "auto_allow_readonly", label: t("acp.permission.readonly") },
                      { value: "delegate", label: t("acp.permission.delegate") },
                    ]}
                  />
                </Field>
              </div>
              <div className="grid2 acp-fields-top">
                <Field label={t("acp.field.idleTtl")} hint={t("acp.field.idleTtlHint")}>
                  <input className="mono" inputMode="numeric" value={String(form.options.idle_ttl_secs)} onChange={(e) => setOpt("idle_ttl_secs", Number(e.target.value.replace(/\D/g, "")) || 0)} />
                </Field>
                <Field label={t("acp.field.startup")}>
                  <input className="mono" inputMode="numeric" value={String(form.options.startup_timeout_secs)} onChange={(e) => setOpt("startup_timeout_secs", Number(e.target.value.replace(/\D/g, "")) || 30)} />
                </Field>
              </div>
              <div className="acp-inline-pill acp-pill-start">
                <Toggle checked={form.options.auto_restart} onChange={(v) => setOpt("auto_restart", v)} label={t("acp.field.autoRestart")} />
              </div>
              <div className="acp-recessed-panel">
                <div className="acp-mcp-row">
                  <div className="acp-mcp-lead">
                    <span className="acp-mcp-lead-label">{t("acp.field.forwardMcp")}</span>
                    <SegmentedControl<ForwardMcp>
                      size="sm"
                      ariaLabel={t("acp.field.forwardMcp")}
                      value={form.options.forward_mcp}
                      onChange={(v) => setOpt("forward_mcp", v)}
                      options={[
                        { value: "none", label: t("acp.forward.none") },
                        { value: "selected", label: t("acp.forward.selected") },
                        { value: "all", label: t("acp.forward.all") },
                      ]}
                    />
                  </div>
                  {form.options.forward_mcp === "selected" && (servers.data ?? []).length > 0 && (
                    <div className="acp-mcp-list">
                      {(servers.data ?? []).map((s) => {
                        // An active plugin's servers always go along (`plugin:<id>:<name>`).
                        const plugin = s.id.startsWith("plugin:");
                        return (
                          <Checkbox
                            key={s.id}
                            checked={(plugin && s.is_enabled) || form.options.forward_mcp_ids.includes(s.id)}
                            disabled={plugin}
                            onChange={(on) => setOpt("forward_mcp_ids", on ? [...form.options.forward_mcp_ids, s.id] : form.options.forward_mcp_ids.filter((x) => x !== s.id))}
                            label={plugin ? t("acp.forward.pluginServer", { name: s.name }) : s.name}
                          />
                        );
                      })}
                    </div>
                  )}
                </div>
                <div className="acp-mcp-internal">
                  <Toggle
                    checked={form.options.expose_oort_internal_mcp}
                    onChange={(v) => setOpt("expose_oort_internal_mcp", v)}
                    label={t("acp.field.internalMcp")}
                    description={t("acp.field.internalMcpHint")}
                  />
                  {form.options.expose_oort_internal_mcp && (
                    <div className="acp-row-grid">
                      <div className="field">
                        <label>{t("acp.field.sessionControl")}</label>
                        <SegmentedControl
                          size="sm"
                          value={form.options.session_control ?? "off"}
                          onChange={(v) => setOpt("session_control", v)}
                          options={[
                            { value: "off", label: t("acp.sessionControl.off") },
                            { value: "read_only", label: t("acp.sessionControl.readOnly") },
                            { value: "control", label: t("acp.sessionControl.control") },
                          ]}
                        />
                        <span className="hint">{t("acp.field.sessionControlHint")}</span>
                      </div>
                      {(form.options.session_control ?? "off") !== "off" && (
                        <div className="field">
                          <label>{t("acp.field.sessionControlScope")}</label>
                          <SegmentedControl
                            size="sm"
                            value={form.options.session_control_scope ?? "same_project"}
                            onChange={(v) => setOpt("session_control_scope", v)}
                            options={[
                              { value: "same_project", label: t("acp.sessionControlScope.sameProject") },
                              { value: "all", label: t("acp.sessionControlScope.all") },
                            ]}
                          />
                        </div>
                      )}
                    </div>
                  )}
                </div>
              </div>
            </section>

            <section className="acp-section acp-card-footer">
              <div className="acp-footer-left">
                <button type="button" className="primary" disabled={saving || !valid} onClick={() => void save()}>
                  <CheckIcon size={14} />
                  {current ? t("common.save") : t("common.create")}
                </button>
                {isNew && (
                  <button type="button" className="ghost" disabled={saving} onClick={() => navigate("acp")}>
                    {t("common.cancel")}
                  </button>
                )}
              </div>
              {current && (
                <button type="button" className="btn acp-delete-btn" onClick={() => setConfirm(true)}>
                  <TrashIcon size={14} />
                  {t("acp.remove")}
                </button>
              )}
            </section>
          </div>
          </div>
        )}
      </SplitView>
      {modals}
    </>
  );
}
