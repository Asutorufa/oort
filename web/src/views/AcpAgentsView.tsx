import { AnimatePresence } from "motion/react";
import { useCallback, useState } from "react";
import { errorText } from "../api";
import { acp, CODEX_APP_SERVER_PRESET, transportLabel, type AcpAgent, type AcpOptions, type AcpPreset, type AcpProbe } from "../api/acp";
import { BotIcon, PlayIcon, RefreshIcon, Spinner, TrashIcon } from "../brand/Icons";
import { AcpSessionsDialog } from "../components/chat/AcpSessionsDialog";
import { ConfirmModal, ErrorBar } from "../components/common";
import { useToast } from "../components/common/Toast";
import { AdvancedSection } from "../components/settings/acp/AdvancedSection";
import { ConnectionSection } from "../components/settings/acp/ConnectionSection";
import { ImportModal } from "../components/settings/acp/ImportModal";
import { ProbeSection, type Probe } from "../components/settings/acp/ProbeSection";
import { DefaultsSection, McpSection } from "../components/settings/acp/SessionSections";
import { AcpAuthCard, AcpSessionsButton } from "../components/settings/AcpPhase3Cards";
import { AddMenu } from "../components/settings/AddMenu";
import { EmptyState, HeaderActions, MasterList, SplitView, useAutoSelect } from "../components/settings/MasterDetail";
import { navigate } from "../hooks/useHashRoute";
import { useMachines } from "../hooks/useMachines";
import { useResetOn } from "../hooks/useResetOn";
import { useResource } from "../hooks/useResource";
import { useT } from "../i18n";
import { blankForm, formOf, isEdited, toForm, toInput, type AcpForm } from "../lib/acpForm";
import { placeOfRoot, sshIdOf } from "../lib/place";
import { protocolBadgeLabel } from "../lib/sessionGoal";

/** Presets of the server that only choose the transport, with their names here. */
const CUSTOM_PRESETS = {
  "custom-stdio": "acp.customStdio",
  "custom-ssh": "acp.customSsh",
  "custom-http": "acp.customHttp",
} as const;

export function AcpAgentsView({ selected }: { selected: string | null }) {
  const t = useT();
  const toast = useToast();
  const list = useResource(acp.list);
  const presets = useResource(acp.presets);
  const { name: machineName } = useMachines();
  const isNew = selected === "new";
  const current = isNew ? null : (list.data?.find((a) => a.id === selected) ?? null);
  const [form, setForm] = useState<AcpForm>(blankForm);
  const [prefill, setPrefill] = useState<AcpForm | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const [importing, setImporting] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  const [probes, setProbes] = useState<Record<string, Probe>>({});

  useAutoSelect("acp", list.data, selected);

  useResetOn([current?.id, current?.updated_at, isNew, prefill], () => {
    setForm(current ? formOf(current) : (prefill ?? blankForm));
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

  const set = <K extends keyof AcpForm>(k: K, v: AcpForm[K]) => setForm((f) => ({ ...f, [k]: v }));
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

  const startNew = (from: AcpForm | null) => {
    setPrefill(from);
    setProbes((p) => {
      const next = { ...p };
      delete next.new;
      return next;
    });
    navigate("acp", "new");
  };
  const fromPreset = (p: AcpPreset) => startNew(toForm(p.agent.name, true, p.agent.transport, p.agent.options));

  const allPresets = (() => {
    const serverPresets = presets.data ?? [];
    const hasCodexAppServer = serverPresets.some(
      (p) => p.id === "codex-app-server" || p.agent.options?.protocol === "codex_app_server",
    );
    return hasCodexAppServer ? serverPresets : [...serverPresets, CODEX_APP_SERVER_PRESET];
  })();

  // The known agents, then the bare transports for any other one.
  const choice = (p: AcpPreset) => ({
    id: p.id,
    label: p.id in CUSTOM_PRESETS ? t(CUSTOM_PRESETS[p.id as keyof typeof CUSTOM_PRESETS]) : p.name,
    hint: p.description,
    onPick: () => fromPreset(p),
  });
  const custom = allPresets.filter((p) => p.id in CUSTOM_PRESETS).map(choice);
  const addGroups = [
    allPresets.filter((p) => !(p.id in CUSTOM_PRESETS)).map(choice),
    custom.length > 0 ? custom : [{ id: "custom", label: t("acp.presetCustom"), onPick: () => startNew(null) }],
    [{ id: "import", label: t("acp.import"), onPick: () => setImporting(true) }],
  ];

  const headerActions = (
    <HeaderActions>
      <AddMenu label={t("acp.add")} groups={addGroups} />
    </HeaderActions>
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
        <EmptyState icon={<BotIcon size={20} />} title={t("acp.emptyTitle")} menu={<AddMenu plain label={t("acp.add")} groups={addGroups} />}>
          {t("acp.emptyHint")}
        </EmptyState>
        {modals}
      </>
    );

  const probeId = current?.id ?? "new";
  const probe = probes[probeId] ?? stored(current);
  const valid = form.name.trim() !== "" && (form.kind === "remote" ? form.url.trim() !== "" : form.command.trim() !== "") && (form.kind !== "machine" || form.place !== "");
  const report = probe?.state === "done" ? probe.report : null;
  // The test of a saved agent is stored with it, so it only runs when the form says the same.
  const test = () => void runProbe(probeId, () => (current && !isEdited(form, current) ? acp.test(current.id) : acp.testDraft(toInput(form), current?.id)));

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
          <div className="acp-agent">
            <header className="acp-identity">
              <span className="ssh-title-icon">
                <BotIcon size={18} />
              </span>
              <div className="ssh-title-text">
                <div className="acp-title-row">
                  <h2>{current ? current.name : t("acp.new")}</h2>
                  <span className={`acp-proto-pill ${form.options.protocol === "codex_app_server" ? "codex" : "acp"}`}>{protocolBadgeLabel(form.options.protocol)}</span>
                </div>
                {current && (
                  <span className="ssh-muted mono acp-id-chip" title={current.id}>
                    {current.id}
                  </span>
                )}
              </div>
              <span className="spacer" />
              <div className="acp-identity-actions">
                {current && <AcpSessionsButton probe={report} onOpen={() => setBrowsing(true)} />}
                <button type="button" className="btn small" title={t("acp.testHint")} disabled={probe?.state === "running" || !valid} onClick={test}>
                  {probe?.state === "running" ? <Spinner size={12} /> : probe ? <RefreshIcon size={12} /> : <PlayIcon size={12} />}
                  {t(probe ? "acp.retest" : "acp.test")}
                </button>
              </div>
            </header>

            <ProbeSection probe={probe} />
            {current && (
              <AcpAuthCard className="acp-section" agent={current} probe={report} onProbe={(r) => setProbes((p) => ({ ...p, [current.id]: { state: "done", report: r } }))} />
            )}
            <ConnectionSection agentId={current?.id} form={form} setForm={setForm} set={set} setOpt={setOpt} />
            <DefaultsSection options={form.options} setOpt={setOpt} probe={report} />
            <McpSection options={form.options} setOpt={setOpt} ssh={form.kind === "machine" && !!sshIdOf(form.place)} />
            <AdvancedSection key={probeId} agentId={current?.id} form={form} set={set} setOpt={setOpt} />

            <div className="pf-footer">
              <div className="pf-actions">
                {current && (
                  <button type="button" className="pf-btn acp-remove" onClick={() => setConfirm(true)}>
                    <TrashIcon size={14} />
                    {t("acp.remove")}
                  </button>
                )}
                <div className="pf-actions-commit">
                  {isNew && (
                    <button type="button" className="pf-btn quiet" disabled={saving} onClick={() => navigate("acp")}>
                      {t("common.cancel")}
                    </button>
                  )}
                  <button type="button" className="pf-btn save" disabled={saving || !valid} onClick={() => void save()}>
                    {saving && <Spinner size={13} />}
                    {current ? t("common.save") : t("common.create")}
                  </button>
                </div>
              </div>
            </div>
          </div>
        )}
      </SplitView>
      {modals}
    </>
  );
}
