import { AnimatePresence } from "motion/react";
import { useState } from "react";
import { acp, projects } from "../../api";
import { triggers, type Trigger, type TriggerDelivery, type TriggerInput } from "../../api/automation";
import { sandbox } from "../../api/sandbox";
import { BoltIcon, CopyIcon, SendIcon } from "../../brand/Icons";
import { ConfirmModal, copyText, ErrorBar } from "../../components/common";
import { useToast } from "../../components/common/Toast";
import { EmptyState, SettingsLoading, useAutoSelect } from "../../components/settings/MasterDetail";
import { Checkbox, SegmentedControl, Select } from "../../components/ui";
import { href, navigate, replace } from "../../hooks/useHashRoute";
import { useResource } from "../../hooks/useResource";
import { useViewport } from "../../hooks/useViewport";
import { useI18n, type T } from "../../i18n";
import { duration } from "../../lib/cadence";
import { AuAction, AuDot, AuField, AuHead, AuMore, AuPill, AuPrimary, AuSection, AuShell, CommitInput, CommitText, NumberInput, useChange, usePresets, type MenuEntry } from "./kit";
import { AutoRunField, TriggerDialog, TriggerLimitsDialog } from "./TriggerDialogs";

/** The project select's value for `project_routing = "auto"`. */
const AUTO = "@auto";
const path = (t: Trigger) => `/api/webhooks/${t.id}`;
const authName = (t: Trigger) => (t.auth_kind === "hmac-sha256" ? "HMAC-SHA256" : "Bearer");

function subtitle(tr: Trigger, t: T, short: boolean): string {
  if (short) return tr.kind === "poll" ? t("trig.every", { secs: tr.interval_secs ?? 0 }) : [`POST ${path(tr)}`, tr.auth_kind !== "plugin" && authName(tr)].filter(Boolean).join(" · ");
  if (tr.kind === "poll") return [t("trig.polling"), t("trig.every", { secs: tr.interval_secs ?? 0 }), t("trig.cursor")].join(" · ");
  return [`POST ${path(tr)}`, tr.auth_kind === "plugin" ? t("trig.byPlugin") : t("trig.verified", { kind: authName(tr) }), t(tr.public ? "trig.publicOn" : "trig.local")].join(" · ");
}

function meta(tr: Trigger, t: T): string {
  const secret = tr.secret_ref ?? (tr.auth_kind === "plugin" ? t("trig.byPlugin") : t("trig.noSecret"));
  if (tr.source === "plugin") return [tr.kind === "webhook" && secret, tr.events.length > 0 && t("trig.events", { list: tr.events.join(", ") }), tr.kind === "poll" && tr.command].filter(Boolean).join(" · ");
  return [`${authName(tr)}: ${secret}`, tr.entity_key_expr && `entity_key: ${tr.entity_key_expr}`, tr.dedup_key_expr && `dedup_key: ${tr.dedup_key_expr}`].filter(Boolean).join(" · ");
}

export function TriggersView({ selected }: { selected: string | null }) {
  const { t } = useI18n();
  const { data, error, loading, reload } = useResource(() => triggers.list(), 10_000);
  const [creating, setCreating] = useState(false);
  useAutoSelect("triggers", data, selected);
  if (loading && !data) return <SettingsLoading />;
  const list = data ?? [];
  const current = list.find((x) => x.id === selected);
  return (
    <>
      <AuPrimary label={t("trig.new")} short={t("auto.new")} onClick={() => setCreating(true)} />
      <ErrorBar error={error} />
      {data && !list.length && (
        <EmptyState icon={<BoltIcon size={22} />} title={t("trig.empty.title")} action={{ label: t("trig.new"), onClick: () => setCreating(true) }}>
          {t("trig.empty.body")}
        </EmptyState>
      )}
      {list.length > 0 && (
        <AuShell
          label={t("nav.triggers")}
          items={list.map((x) => ({
            id: x.id,
            title: x.name,
            sub: `${x.plugin_id ?? t("trig.builtin")} · ${x.kind === "poll" ? `poll ${x.interval_secs}s` : "webhook"}`,
            state: !x.enabled ? "off" : x.available && x.secret_ready && !x.last_error ? "on" : "warn",
          }))}
          selected={selected}
          onSelect={(id) => navigate("triggers", id)}
        >
          {current && <TriggerDetail key={current.id} trigger={current} all={list} reload={reload} />}
        </AuShell>
      )}
      <AnimatePresence>
        {creating && (
          <TriggerDialog
            isPublic={list[0]?.public}
            onClose={() => setCreating(false)}
            onSaved={async (x) => {
              setCreating(false);
              await reload();
              navigate("triggers", x.id);
            }}
          />
        )}
      </AnimatePresence>
    </>
  );
}

function TriggerDetail({ trigger: tr, all, reload }: { trigger: Trigger; all: Trigger[]; reload: () => Promise<void> }) {
  const { t, fmt } = useI18n();
  const { isPhone } = useViewport();
  const toast = useToast();
  const change = useChange(reload);
  const deliveries = useResource(() => triggers.deliveries(tr.id), 5_000);
  const projectList = useResource(() => projects.list());
  const presetList = usePresets();
  const agents = useResource(() => acp.list());
  const box = useResource(() => sandbox.get());
  const [dialog, setDialog] = useState<"edit" | "limits" | "delete" | null>(null);
  const save = (patch: TriggerInput) => void change(() => triggers.update(tr.id, patch));
  const generic = tr.source === "generic";
  const poll = tr.kind === "poll";
  // The adapter is part of the trigger; a plugin's other one is a trigger of its own.
  const sibling = all.find((x) => x.plugin_id && x.plugin_id === tr.plugin_id && x.kind !== tr.kind);

  const test = async () => {
    await change(async () => {
      const r = await triggers.test(tr.id);
      toast(r.action === "polled" ? t("trig.testPolled", { count: r.events ?? 0 }) : t(r.action === "dispatch" ? "trig.testReady" : "trig.testIgnored"));
    });
    await deliveries.reload();
  };
  const more: MenuEntry[] = [
    ...(generic ? [{ label: t("trig.edit"), onClick: () => setDialog("edit") }] : []),
    { label: t("trig.limits"), onClick: () => setDialog("limits") },
    ...(generic ? [{ label: t("common.delete"), danger: true, onClick: () => setDialog("delete") }] : []),
  ];
  const auto = tr.project_routing === "auto";
  const projectNames = new Map((projectList.data ?? []).map((p) => [p.id, p.name]));
  const chosen = new Set(tr.routing_project_ids ?? []);
  const toggleCandidate = (id: string, on: boolean) => {
    const next = new Set(chosen);
    if (on) next.add(id);
    else next.delete(id);
    save({ routing_project_ids: [...next] });
  };
  const homeless = !auto && tr.session_mode === "worktree" && !tr.project_id && !!presetList.data && !presetList.data.find((p) => p.id === tr.preset_id)?.workspace_root;
  const problem = !tr.available ? t("trig.inactive") : !tr.secret_ready ? t("trig.noSecret") : poll && tr.last_error ? tr.last_error : homeless ? t("trig.noProject") : null;
  const driver = tr.driver ? `d:${tr.driver}` : `p:${tr.preset_id ?? ""}`;

  return (
    <>
      <AuHead
        title={tr.name}
        badge={<AuPill>{isPhone ? t(generic ? "trig.builtin" : "trig.plugin") : t(generic ? "trig.badge.generic" : "trig.badge.plugin")}</AuPill>}
        sub={subtitle(tr, t, isPhone)}
        checked={tr.enabled}
        onToggle={(enabled) => save({ enabled })}
        toggleLabel={t("trig.enable")}
        actions={<AuAction icon={<SendIcon size={15} />} label={t("trig.test")} onClick={test} />}
        more={<AuMore entries={more} />}
      />

      <AuSection
        title={t("trig.ingress")}
        note={
          <SegmentedControl
            value={tr.kind}
            ariaLabel={t("trig.ingress")}
            size="sm"
            options={(["webhook", "poll"] as const).map((k) => ({
              value: k,
              label: t(k === "poll" ? "trig.polling" : "trig.webhook"),
              disabled: k !== tr.kind && !sibling,
              title: k !== tr.kind && !sibling ? t("trig.fixedKind") : undefined,
            }))}
            onChange={(k) => k !== tr.kind && sibling && navigate("triggers", sibling.id)}
          />
        }
      >
        <div className="au-grid two">
          {poll ? (
            <AuField label={t("trig.query")}>
              <CommitInput label={t("trig.query")} value={tr.query ?? ""} onCommit={(query) => save({ query })} />
            </AuField>
          ) : (
            <AuField label={t("trig.endpoint")}>
              <CommitInput
                label={t("trig.endpoint")}
                readOnly
                value={`POST ${path(tr)}`}
                suffix={
                  <button
                    type="button"
                    className="au-copy"
                    aria-label={t("common.copy")}
                    title={tr.endpoint_url}
                    onClick={async () => {
                      await copyText(tr.endpoint_url);
                      toast(t("trig.copied"));
                    }}
                  >
                    <CopyIcon size={15} />
                  </button>
                }
              />
            </AuField>
          )}
          {poll ? (
            <AuField label={t("trig.interval")}>
              <div className="au-box">
                <span className="mono au-value">
                  {tr.last_polled_at ? t("trig.lastPoll", { secs: tr.interval_secs ?? 0, when: fmt.relative(Date.parse(tr.last_polled_at)) }) : t("trig.neverPolled", { secs: tr.interval_secs ?? 0 })}
                </span>
              </div>
            </AuField>
          ) : generic ? (
            <AuField label={t("trig.condition")}>
              <CommitInput label={t("trig.condition")} placeholder={t("trig.conditionAny")} value={tr.filter_expr ?? ""} onCommit={(filter_expr) => save({ filter_expr })} />
            </AuField>
          ) : (
            <AuField label={t("trig.signature")}>
              <div className="au-box">
                <span className="mono au-value">{tr.auth_kind === "plugin" ? t("trig.byPlugin") : `${tr.auth_kind} · ${tr.effective_header}`}</span>
              </div>
            </AuField>
          )}
        </div>
        {!isPhone && (
          <div className="au-foot between">
            <div className="au-foot-pair">
              <span className="au-muted">{t("trig.meta")}</span>
              <span className="mono au-foot-value" title={meta(tr, t)}>
                {meta(tr, t)}
              </span>
            </div>
            <span className={`mono au-foot-state ${problem ? "warn" : "ok"}`} title={problem ?? undefined}>
              {problem ?? (tr.effective_header === "X-Hub-Signature-256" && !poll ? "X-GitHub-Delivery dedup" : "dedup: on")}
            </span>
          </div>
        )}
      </AuSection>

      <AuSection title={t(isPhone ? "trig.routingShort" : "trig.routing")} note={<AuPill tone="plain">{t(isPhone ? "trig.framingShort" : "trig.framing")}</AuPill>}>
        <div className="au-grid four">
          <AuField label={t("trig.project")}>
            <Select
              className="mono"
              value={auto ? AUTO : tr.project_id ?? ""}
              ariaLabel={t("trig.project")}
              onChange={(id) => save(id === AUTO ? { project_routing: "auto" } : { project_routing: "fixed", project_id: id || null })}
              options={[
                { value: AUTO, label: t("trig.autoRoute") },
                { value: "", label: t("auto.none") },
                ...(projectList.data ?? []).map((p) => ({ value: p.id, label: p.name })),
              ]}
            />
          </AuField>
          <AuField label={t("auto.sessionMode")}>
            <Select
              value={tr.session_mode}
              ariaLabel={t("auto.sessionMode")}
              onChange={(session_mode) => save({ session_mode })}
              options={(["worktree", "new_session"] as const).map((v) => ({ value: v, label: t(`trig.mode.${v}`) }))}
            />
          </AuField>
          <AuField label={t("trig.driver")}>
            <Select
              className="mono"
              value={driver}
              ariaLabel={t("trig.driver")}
              onChange={(v) => save(v.startsWith("d:") ? { driver: v.slice(2), preset_id: null } : { driver: null, preset_id: v.slice(2) || null })}
              options={[
                { value: "p:", label: `${t("auto.default")} · native` },
                ...(presetList.data ?? []).map((p) => ({ value: `p:${p.id}`, label: `${p.name} · native` })),
                ...(agents.data ?? []).filter((a) => a.enabled || a.id === tr.driver).map((a) => ({ value: `d:${a.id}`, label: a.name })),
              ]}
            />
          </AuField>
          <AuField label={t("trig.concurrent")}>
            <NumberInput label={t("trig.concurrent")} value={tr.max_concurrent} suffix={t("auto.runs")} onCommit={(max_concurrent) => save({ max_concurrent })} />
          </AuField>
        </div>
        {auto && (
          <div className="au-grid two">
            <AuField label={t("trig.candidates")} note={<span className="au-muted">{chosen.size ? t("trig.candidatesSome", { count: chosen.size }) : t("trig.candidatesAll")}</span>}>
              <div className="au-checks">
                {(projectList.data ?? []).map((p) => (
                  <Checkbox key={p.id} checked={chosen.has(p.id)} label={p.name} onChange={(on) => toggleCandidate(p.id, on)} />
                ))}
                {projectList.data?.length === 0 && <span className="au-muted">{t("trig.noProjects")}</span>}
              </div>
            </AuField>
            <AuField label={t("trig.routingHints")}>
              <CommitText label={t("trig.routingHints")} mono={false} value={tr.routing_instructions ?? ""} onCommit={(routing_instructions) => save({ routing_instructions: routing_instructions || null })} />
            </AuField>
          </div>
        )}
        <AutoRunField value={tr.auto_run} onChange={(auto_run) => save({ auto_run })} />
        <AuField label={t("trig.prompt")}>
          <CommitText label={t("trig.prompt")} value={tr.prompt_template} onCommit={(prompt_template) => save({ prompt_template })} />
        </AuField>
        {!isPhone && (
          <div className="au-foot between">
            <span className="mono au-foot-value">
              reuse_session_for_entity: {String(tr.reuse_session_for_entity)} · {t("trig.lock")}
            </span>
            <span className="au-muted">{[box.data?.active.enforcing && t("trig.sandbox"), tr.write_back && t("trig.writeBack")].filter(Boolean).join(" · ")}</span>
          </div>
        )}
      </AuSection>

      <AuSection title={t("trig.deliveries")} note={<span className="au-muted mono">trigger_deliveries</span>} className="au-stream">
        <div className="au-rows">
          {(deliveries.data ?? []).map((d) => (
            <DeliveryRow key={d.id} delivery={d} worktree={tr.session_mode === "worktree"} short={isPhone} projects={projectNames} />
          ))}
          {deliveries.data?.length === 0 && <div className="au-row au-muted">{t("trig.noDeliveries")}</div>}
        </div>
      </AuSection>

      <AnimatePresence>
        {dialog === "edit" && (
          <TriggerDialog
            trigger={tr}
            isPublic={tr.public}
            onClose={() => setDialog(null)}
            onSaved={async () => {
              setDialog(null);
              await reload();
            }}
          />
        )}
        {dialog === "limits" && (
          <TriggerLimitsDialog
            trigger={tr}
            onClose={() => setDialog(null)}
            onSaved={async () => {
              setDialog(null);
              await reload();
            }}
          />
        )}
        {dialog === "delete" && (
          <ConfirmModal
            title={t("trig.delete")}
            body={t("trig.deleteBody", { name: tr.name })}
            confirmLabel={t("common.delete")}
            cancelLabel={t("common.cancel")}
            onClose={() => setDialog(null)}
            onConfirm={async () => {
              setDialog(null);
              if (await change(() => triggers.remove(tr.id))) replace("triggers");
            }}
          />
        )}
      </AnimatePresence>
    </>
  );
}

function DeliveryRow({ delivery: d, worktree, short, projects }: { delivery: TriggerDelivery; worktree: boolean; short: boolean; projects: Map<string, string> }) {
  const { t, fmt } = useI18n();
  const failed = d.status === "error" || d.run_status === "error" || d.run_status === "cancelled";
  const quiet = d.status === "deduplicated" || d.status === "ignored" || d.status === "throttled";
  const stored = d.run_status === "created";
  const wrote = d.write_back ? [d.write_back.target, d.write_back.detail].filter(Boolean).join(" ") : null;
  const ago = fmt.relative(Date.parse(d.received_at));
  const facts = quiet
    ? d.status === "deduplicated" ? t("trig.retry", { when: ago }) : ago
    : wrote
      ? short ? wrote : t("trig.wroteBack", { what: wrote })
      : d.status === "queued" || stored ? ago : [duration(d.received_at, d.finished_at), !short && worktree && d.session_id && "Worktree"].filter(Boolean).join(" · ");
  const id = `deliv_${d.id.slice(-5)}`;
  const reason = failed && d.error_message;
  const routed = d.routing_reason != null || d.routed_project_id != null;
  const target = d.routed_project_id ? projects.get(d.routed_project_id) ?? d.routed_project_id : t("trig.unassigned");
  const routing = routed ? t("trig.routedTo", { project: target, reason: d.routing_reason || "—" }) : null;
  return (
    <div className={`au-row ${reason || routing ? "with-reason" : ""}`} title={d.summary ?? undefined}>
      <div className="au-row-main">
        <AuDot state={failed ? "danger" : quiet ? "warn" : d.status === "queued" ? "off" : "on"} />
        <span className={`mono au-row-text ${quiet ? "quiet" : ""}`}>{short ? d.entity_key ?? id : [id, d.entity_key].filter(Boolean).join(" · ")}</span>
        <AuPill tone={failed ? "danger" : quiet ? "warn" : "accent"}>{t(`trig.status.${failed ? "error" : stored ? "created" : d.status}`)}</AuPill>
      </div>
      <div className="au-row-side">
        <span className={`mono au-row-facts ${d.write_back && !d.write_back.ok ? "warn" : ""}`}>{facts}</span>
        {d.session_id && <a href={href("chat", d.session_id)}>{t(short ? "auto.open" : "auto.openSession")}</a>}
      </div>
      {routing && <p className="au-row-reason au-row-note">{routing}</p>}
      {reason && <p className="au-row-reason">{reason}</p>}
    </div>
  );
}
