import { useState } from "react";
import { errorText, projects } from "../../api";
import { triggers, type Trigger, type TriggerInput } from "../../api/automation";
import { BoltIcon } from "../../brand/Icons";
import { Select, Switch } from "../../components/ui";
import { useResource } from "../../hooks/useResource";
import { useT } from "../../i18n";
import { AuDialog, AuField, AuInput, AuPill, PolicySelect } from "./kit";
import { ModelFields, modelChoice } from "./ModelFields";

type Auth = "bearer" | "hmac" | "gitlab";

const AUTH: Record<Auth, { label: string; input: TriggerInput }> = {
  bearer: { label: "Bearer", input: { auth_kind: "bearer", auth_header: null, auth_prefix: null } },
  hmac: { label: "HMAC-SHA256", input: { auth_kind: "hmac-sha256", auth_header: null, auth_prefix: null } },
  gitlab: { label: "X-Gitlab-Token", input: { auth_kind: "bearer", auth_header: "X-Gitlab-Token", auth_prefix: null } },
};

const authOf = (t?: Trigger): Auth => (t?.auth_kind === "hmac-sha256" ? "hmac" : t?.auth_header?.toLowerCase() === "x-gitlab-token" ? "gitlab" : "bearer");

/** Saves with `send`; keeps the dialog open with the server's message when it refuses. */
function useSubmit(send: () => Promise<Trigger>, onSaved: (t: Trigger) => void) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const submit = async () => {
    setBusy(true);
    setError(null);
    try {
      onSaved(await send());
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
    }
  };
  return { busy, error, submit };
}

/** Whether events run the agent, or only wait in the chat list (#280). */
export function AutoRunField({ value, onChange }: { value: boolean; onChange: (on: boolean) => void }) {
  const t = useT();
  return (
    <AuField label={t("trig.autoRun")}>
      <div className="au-box">
        <span className="au-value">{t(value ? "trig.autoRunOn" : "trig.autoRunOff")}</span>
        <Switch size="sm" checked={value} onChange={onChange} ariaLabel={t("trig.autoRun")} />
      </div>
    </AuField>
  );
}

/** New (or existing) generic webhook: an external JSON payload mapped to a session (#205). */
export function TriggerDialog({ trigger, isPublic, onClose, onSaved }: { trigger?: Trigger; isPublic?: boolean; onClose: () => void; onSaved: (t: Trigger) => void }) {
  const t = useT();
  const list = useResource(() => projects.list());
  const [id, setId] = useState(trigger?.id ?? "");
  const [auth, setAuth] = useState<Auth>(authOf(trigger));
  const [secret, setSecret] = useState(trigger?.secret_ref ?? "env:");
  const [filter, setFilter] = useState(trigger?.filter_expr ?? "");
  const [entity, setEntity] = useState(trigger?.entity_key_expr ?? "");
  const [dedup, setDedup] = useState(trigger?.dedup_key_expr ?? "");
  const [prompt, setPrompt] = useState(trigger?.prompt_template ?? "");
  const [project, setProject] = useState<string | null>(trigger?.project_id ?? null);
  const [mode, setMode] = useState(trigger?.session_mode ?? "worktree");
  const [reuse, setReuse] = useState(trigger?.reuse_session_for_entity ?? true);
  const [autoRun, setAutoRun] = useState(trigger?.auto_run ?? true);
  const [model, setModel] = useState(modelChoice(trigger));
  const { busy, error, submit } = useSubmit(() => {
    const input: TriggerInput = {
      ...(trigger && authOf(trigger) === auth ? {} : AUTH[auth].input),
      secret_ref: secret.trim(),
      filter_expr: filter,
      entity_key_expr: entity,
      dedup_key_expr: dedup,
      prompt_template: prompt,
      project_id: project ?? list.data?.[0]?.id ?? null,
      session_mode: mode,
      reuse_session_for_entity: reuse,
      auto_run: autoRun,
    };
    return trigger ? triggers.update(trigger.id, input) : triggers.create({ ...input, ...model, id: id.trim(), name: id.trim() });
  }, onSaved);
  const ready = id.trim() && secret.trim() && secret.trim() !== "env:" && prompt.trim();
  return (
    <AuDialog
      icon={<BoltIcon size={18} />}
      title={t(trigger ? "trig.modal.edit" : "trig.modal.title")}
      sub={t("trig.modal.sub")}
      foot={t("trig.modal.foot", { count: trigger?.max_concurrent ?? 2 })}
      submitLabel={trigger ? t("common.save") : t("trig.modal.create")}
      onClose={onClose}
      onSubmit={submit}
      busy={busy}
      disabled={!ready}
      error={error}
    >
      <div className="au-grid two">
        <AuField label={t("trig.modal.id")}>
          <AuInput label={t("trig.modal.id")} autoFocus={!trigger} disabled={!!trigger} placeholder="ci-failure-hook" value={id} onChange={(v) => setId(v.toLowerCase().replace(/[^a-z0-9-]/g, "-"))} />
        </AuField>
        <AuField label={t("trig.modal.auth")}>
          <div className="au-box au-auth">
            <Select variant="ghost" className="mono" value={auth} onChange={setAuth} ariaLabel={t("trig.modal.auth")} options={(Object.keys(AUTH) as Auth[]).map((a) => ({ value: a, label: AUTH[a].label }))} />
            <span className="au-affix">·</span>
            <input type="text" className="mono" aria-label={t("trig.secretRef")} spellCheck={false} autoComplete="off" placeholder="env:CI_TRIGGER_TOKEN" value={secret} onChange={(e) => setSecret(e.target.value)} />
          </div>
        </AuField>
      </div>
      <div className="au-endpoint">
        <div>
          <span className="au-muted">{t("trig.modal.endpoint")}</span>
          <div className="mono">POST /api/webhooks/{id || "…"}</div>
        </div>
        {isPublic !== false && isPublic !== undefined && (
          <AuPill tone="plain" mono>
            <span className="ok">{t("trig.modal.public")}</span>
          </AuPill>
        )}
      </div>
      <div className="au-match">
        <div className="au-match-head">
          <b>{t("trig.modal.matching")}</b>
          <span className="au-muted mono">JSONPath</span>
        </div>
        <div className="au-grid three">
          <AuField label={t("trig.modal.filter")}>
            <AuInput label={t("trig.modal.filter")} placeholder={'$.conclusion == "failure"'} value={filter} onChange={setFilter} />
          </AuField>
          <AuField label="entity_key">
            <AuInput label="entity_key" placeholder="$.pull_request.number" value={entity} onChange={setEntity} />
          </AuField>
          <AuField label="dedup_key">
            <AuInput label="dedup_key" placeholder="$.run_id" value={dedup} onChange={setDedup} />
          </AuField>
        </div>
      </div>
      <AuField label={t("trig.modal.prompt")} note={<span className="au-muted mono">{t("trig.modal.framed")}</span>}>
        <textarea
          className="au-text mono"
          rows={2}
          aria-label={t("trig.prompt")}
          placeholder={'Investigate CI failure "{{payload.title}}" on commit {{payload.sha}} in an isolated worktree and propose a minimal fix.'}
          value={prompt}
          onChange={(e) => setPrompt(e.target.value)}
        />
      </AuField>
      <div className="au-grid three">
        <AuField label={t("trig.project")}>
          <Select className="mono" value={project ?? list.data?.[0]?.id} onChange={setProject} placeholder={t("trig.pickProject")} ariaLabel={t("trig.project")} options={(list.data ?? []).map((p) => ({ value: p.id, label: p.name }))} />
        </AuField>
        <AuField label={t("auto.sessionMode")}>
          <Select value={mode} onChange={setMode} ariaLabel={t("auto.sessionMode")} options={(["worktree", "new_session"] as const).map((v) => ({ value: v, label: t(`trig.mode.${v}`) }))} />
        </AuField>
        <AuField label={t("trig.reuse")}>
          <div className="au-box">
            <span className="au-value">{t("trig.reuseOn")}</span>
            <Switch size="sm" checked={reuse} onChange={setReuse} ariaLabel={t("trig.reuseOn")} />
          </div>
        </AuField>
      </div>
      <AutoRunField value={autoRun} onChange={setAutoRun} />
      {!trigger && <ModelFields value={model} onChange={setModel} />}
    </AuDialog>
  );
}

const whole = (v: string, min: number) => /^\d+$/.test(v) && Number(v) >= min;

/** What the trigger's page does not show: its model, its secret, and how much a run may do. */
export function TriggerLimitsDialog({ trigger: tr, onClose, onSaved }: { trigger: Trigger; onClose: () => void; onSaved: (t: Trigger) => void }) {
  const t = useT();
  const [secret, setSecret] = useState(tr.secret_ref ?? "");
  const [policy, setPolicy] = useState(tr.tool_policy);
  const [turns, setTurns] = useState(String(tr.max_turns));
  const [budget, setBudget] = useState(tr.max_budget_usd == null ? "" : String(tr.max_budget_usd));
  const [cooldown, setCooldown] = useState(String(tr.cooldown_secs));
  const [interval, setInterval] = useState(String(tr.interval_secs ?? 120));
  const [reuse, setReuse] = useState(tr.reuse_session_for_entity);
  const [model, setModel] = useState(modelChoice(tr));
  const [driver, setDriver] = useState<string | null>(tr.driver ?? null);
  const poll = tr.kind === "poll";
  const { busy, error, submit } = useSubmit(
    () =>
      triggers.update(tr.id, {
        ...(poll ? { interval_secs: Number(interval) } : { secret_ref: secret.trim() || null }),
        // An agent replaces the preset, as on the trigger's page; its provider and model are
        // kept for when it is switched back.
        ...(driver ? { driver, ...(tr.driver ? {} : { preset_id: null }) } : { driver: null, ...model }),
        tool_policy: policy,
        max_turns: Number(turns),
        max_budget_usd: budget.trim() ? Number(budget) : null,
        cooldown_secs: Number(cooldown),
        reuse_session_for_entity: reuse,
      }),
    onSaved,
  );
  const ready = whole(turns, 1) && whole(cooldown, 0) && (!poll || whole(interval, 10)) && (!budget.trim() || Number(budget) > 0);
  const unit = (text: string) => <span className="au-muted">{text}</span>;
  return (
    <AuDialog icon={<BoltIcon size={18} />} title={t("trig.limitsTitle")} sub={tr.name} submitLabel={t("common.save")} onClose={onClose} onSubmit={submit} busy={busy} disabled={!ready} error={error}>
      <ModelFields value={model} onChange={setModel} driver={driver} onDriver={setDriver} />
      <div className="au-grid two">
        {poll ? (
          <AuField label={t("trig.interval")} note={unit(t("trig.seconds"))}>
            <AuInput label={t("trig.interval")} value={interval} onChange={setInterval} />
          </AuField>
        ) : (
          <AuField label={t("trig.secretRef")}>
            <AuInput label={t("trig.secretRef")} placeholder="env:NAME" value={secret} onChange={setSecret} disabled={tr.auth_kind === "plugin"} />
          </AuField>
        )}
        <AuField label={t("auto.toolPolicy")}>
          <PolicySelect value={policy} onChange={setPolicy} />
        </AuField>
      </div>
      <div className="au-grid two">
        <AuField label={t("auto.maxTurns")} note={unit(t("auto.turns"))}>
          <AuInput label={t("auto.maxTurns")} value={turns} onChange={setTurns} />
        </AuField>
        <AuField label={t("auto.maxBudget")} note={unit("$")}>
          <AuInput label={t("auto.maxBudget")} placeholder={t("auto.unlimited")} value={budget} onChange={setBudget} />
        </AuField>
        <AuField label={t("trig.cooldown")} note={unit(t("trig.seconds"))}>
          <AuInput label={t("trig.cooldown")} value={cooldown} onChange={setCooldown} />
        </AuField>
        <AuField label={t("trig.reuse")}>
          <div className="au-box">
            <span className="au-value">{t("trig.reuseOn")}</span>
            <Switch size="sm" checked={reuse} onChange={setReuse} ariaLabel={t("trig.reuseOn")} />
          </div>
        </AuField>
      </div>
    </AuDialog>
  );
}
