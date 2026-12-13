import { AnimatePresence } from "motion/react";
import { useState } from "react";
import { schedules, type Schedule, type ScheduleInput, type ScheduleRun } from "../../api/automation";
import { errorText, projects } from "../../api";
import { ClockIcon, PlayIcon } from "../../brand/Icons";
import { ConfirmModal, ErrorBar } from "../../components/common";
import { EmptyState, SettingsLoading, useAutoSelect } from "../../components/settings/MasterDetail";
import { SegmentedControl, Select } from "../../components/ui";
import { href, navigate, replace } from "../../hooks/useHashRoute";
import { useResource } from "../../hooks/useResource";
import { useViewport } from "../../hooks/useViewport";
import { useI18n, type T } from "../../i18n";
import { duration, readCron, usd, weekday, withCadence, zoned, type Cadence } from "../../lib/cadence";
import { AuAction, AuDialog, AuDot, AuField, AuHead, AuInput, AuMore, AuPill, AuPrimary, AuSection, AuShell, BudgetInput, CommitInput, CommitText, NumberInput, PolicySelect, useChange, usePresets } from "./kit";
import { ModelFields, modelChoice } from "./ModelFields";

const CADENCES: Cadence[] = ["hourly", "daily", "weekdays", "weekly"];
const HM: Intl.DateTimeFormatOptions = { hour: "2-digit", minute: "2-digit", hourCycle: "h23" };
const MD: Intl.DateTimeFormatOptions = { month: "short", day: "numeric" };

/** "Weekdays · 08:30 JST", for the list. */
function shortLabel(s: Schedule, t: T, locale: string): string {
  const c = readCron(s.cron_expr);
  const what = c.kind === "custom" ? s.cron_expr : c.kind === "weekly" ? weekday(c.day, locale) : t(`sched.every.${c.kind}`);
  const when = !s.enabled ? t("auto.paused") : c.kind === "hourly" ? "" : `${c.time} ${s.zone}`.trim();
  return [what, when].filter(Boolean).join(" · ");
}

function longLabel(s: Schedule, t: T, locale: string): string {
  const c = readCron(s.cron_expr);
  const every =
    c.kind === "custom" ? `${s.cron_expr} ${s.zone}` : c.kind === "hourly" ? t("sched.sub.hourly") : t(`sched.sub.${c.kind}`, { time: c.time, zone: s.zone, day: weekday(c.day, locale) });
  if (!s.enabled) return `${every} · ${t("auto.paused")}`;
  return s.next_run_at ? `${every} · ${t("sched.next", { date: zoned(s.next_run_at, s.timezone, locale, { weekday: "short", ...MD }) })}` : every;
}

export function SchedulesView({ selected }: { selected: string | null }) {
  const { t, locale } = useI18n();
  const { data, error, loading, reload } = useResource(() => schedules.list(), 10_000);
  const [creating, setCreating] = useState(false);
  useAutoSelect("schedules", data, selected);
  if (loading && !data) return <SettingsLoading />;
  const list = data ?? [];
  const current = list.find((s) => s.id === selected);
  return (
    <>
      <AuPrimary label={t("sched.new")} short={t("auto.new")} onClick={() => setCreating(true)} />
      <ErrorBar error={error} />
      {data && !list.length && (
        <EmptyState icon={<ClockIcon size={22} />} title={t("sched.empty.title")} action={{ label: t("sched.new"), onClick: () => setCreating(true) }}>
          {t("sched.empty.body")}
        </EmptyState>
      )}
      {list.length > 0 && (
        <AuShell
          label={t("nav.schedules")}
          items={list.map((s) => ({ id: s.id, title: s.name, sub: shortLabel(s, t, locale), state: s.enabled ? "on" : "off" }))}
          selected={selected}
          onSelect={(id) => navigate("schedules", id)}
        >
          {current && <ScheduleDetail key={current.id} schedule={current} reload={reload} />}
        </AuShell>
      )}
      <AnimatePresence>
        {creating && (
          <ScheduleDialog
            onClose={() => setCreating(false)}
            onSaved={async (s) => {
              setCreating(false);
              await reload();
              navigate("schedules", s.id);
            }}
          />
        )}
      </AnimatePresence>
    </>
  );
}

function ScheduleDetail({ schedule: s, reload }: { schedule: Schedule; reload: () => Promise<void> }) {
  const { t, locale } = useI18n();
  const { isPhone } = useViewport();
  const runs = useResource(() => schedules.runs(s.id), 5_000);
  const change = useChange(reload);
  const [dialog, setDialog] = useState<"edit" | "delete" | null>(null);
  const save = (patch: ScheduleInput) => void change(() => schedules.update(s.id, patch));
  const cadence = readCron(s.cron_expr).kind;
  const upcoming = s.next_runs.map((r) => zoned(r, s.timezone, locale, { ...MD, ...HM }));
  return (
    <>
      <AuHead
        title={s.name}
        sub={isPhone ? [shortLabel(s, t, locale), s.next_run_at && t("sched.nextShort", { date: zoned(s.next_run_at, s.timezone, locale, MD) })].filter(Boolean).join(" · ") : longLabel(s, t, locale)}
        checked={s.enabled}
        onToggle={(enabled) => save({ enabled })}
        toggleLabel={t("sched.enable")}
        actions={
          <AuAction
            icon={<PlayIcon size={15} />}
            label={t("sched.run")}
            disabled={s.running}
            onClick={async () => {
              await change(() => schedules.run(s.id), t("sched.started"));
              await runs.reload();
            }}
          />
        }
        more={<AuMore entries={[{ label: t("sched.edit"), onClick: () => setDialog("edit") }, { label: t("common.delete"), danger: true, onClick: () => setDialog("delete") }]} />}
      />

      <AuSection
        title={t("sched.cadence")}
        className="au-cadence"
        note={
          <SegmentedControl<Cadence | "custom">
            value={cadence}
            ariaLabel={t("sched.cadence")}
            size="sm"
            full={isPhone}
            options={CADENCES.map((c) => ({ value: c, label: t(`sched.every.${c}`) }))}
            onChange={(c) => c !== "custom" && c !== cadence && save({ cron_expr: withCadence(s.cron_expr, c) })}
          />
        }
      >
        <div className="au-grid two">
          <AuField label={t("sched.cron")}>
            <CommitInput label={t("sched.cron")} value={s.cron_expr} onCommit={(cron_expr) => save({ cron_expr })} />
          </AuField>
          <AuField label={t("sched.zone")}>
            <ZoneSelect value={s.timezone} onChange={(timezone) => save({ timezone })} />
          </AuField>
        </div>
        {upcoming.length > 0 && !isPhone && (
          <div className="au-foot">
            <span className="au-muted">{t("sched.upcoming")}</span>
            <span className="mono au-foot-value">
              {upcoming.join(" · ")} {s.zone}
            </span>
          </div>
        )}
      </AuSection>

      <AuSection>
        <AuField label={<b>{t("sched.prompt")}</b>}>
          <CommitText label={t("sched.prompt")} value={s.prompt} onCommit={(prompt) => save({ prompt })} />
        </AuField>
        <div className="au-grid four">
          <AuField label={t("auto.sessionMode")}>
            <Select
              value={s.session_mode}
              ariaLabel={t("auto.sessionMode")}
              onChange={(session_mode) => save({ session_mode })}
              options={(["new_session", "reuse_session"] as const).map((v) => ({ value: v, label: t(`sched.mode.${v}`) }))}
            />
          </AuField>
          <AuField label={t("auto.toolPolicy")}>
            <PolicySelect value={s.tool_policy} onChange={(tool_policy) => save({ tool_policy })} />
          </AuField>
          <AuField label={t("auto.maxTurns")}>
            <NumberInput label={t("auto.maxTurns")} value={s.max_turns} suffix={t("auto.turns")} onCommit={(max_turns) => save({ max_turns })} />
          </AuField>
          <AuField label={t("auto.maxBudget")}>
            <BudgetInput value={s.max_budget_usd} onCommit={(max_budget_usd) => save({ max_budget_usd })} />
          </AuField>
        </div>
      </AuSection>

      <AuSection title={t("sched.history")} note={<span className="au-muted">{t("sched.days")}</span>} className="au-stream">
        <div className="au-rows">
          {(runs.data ?? []).map((r) => (
            <RunRow key={r.id} run={r} schedule={s} short={isPhone} />
          ))}
          {runs.data?.length === 0 && <div className="au-row au-muted">{t("sched.noRuns")}</div>}
        </div>
      </AuSection>

      <AnimatePresence>
        {dialog === "edit" && (
          <ScheduleDialog
            schedule={s}
            onClose={() => setDialog(null)}
            onSaved={async () => {
              setDialog(null);
              await reload();
            }}
          />
        )}
        {dialog === "delete" && (
          <ConfirmModal
            title={t("sched.delete")}
            body={t("sched.deleteBody", { name: s.name })}
            confirmLabel={t("common.delete")}
            cancelLabel={t("common.cancel")}
            onClose={() => setDialog(null)}
            onConfirm={async () => {
              setDialog(null);
              if (await change(() => schedules.remove(s.id))) replace("schedules");
            }}
          />
        )}
      </AnimatePresence>
    </>
  );
}

function RunRow({ run, schedule, short }: { run: ScheduleRun; schedule: Schedule; short: boolean }) {
  const { t, locale } = useI18n();
  const bad = run.status === "error";
  const reason = bad && run.error_message;
  const quiet = run.status === "skipped" || run.status === "cancelled";
  const day = zoned(run.started_at, schedule.timezone, locale, MD);
  const time = zoned(run.started_at, schedule.timezone, locale, HM);
  const facts = [run.status !== "skipped" && duration(run.started_at, run.finished_at), run.cost_usd != null && usd(run.cost_usd)].filter(Boolean).join(" · ");
  return (
    <div className={`au-row ${reason ? "with-reason" : ""}`} title={reason ? undefined : (run.error_message ?? undefined)}>
      <div className="au-row-main">
        <AuDot state={bad ? "danger" : quiet ? "warn" : run.status === "running" ? "off" : "on"} />
        <span className={`mono au-row-text ${quiet ? "quiet" : ""}`}>
          {day} · {time} {!short && schedule.zone}
        </span>
        <AuPill tone={bad ? "danger" : quiet ? "warn" : "accent"}>{t(`auto.run.${run.status}`)}</AuPill>
      </div>
      <div className="au-row-side">
        <span className="mono au-row-facts">{facts || "—"}</span>
        {run.session_id && <a href={href("chat", run.session_id)}>{t(short ? "auto.open" : "auto.openSession")}</a>}
      </div>
      {reason && <p className="au-row-reason">{reason}</p>}
    </div>
  );
}

const ZONES: string[] = (() => {
  try {
    const all = Intl.supportedValuesOf("timeZone");
    return all.includes("UTC") ? all : ["UTC", ...all];
  } catch {
    return ["UTC"];
  }
})();

function ZoneSelect({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  const { t } = useI18n();
  const zones = ZONES.includes(value) ? ZONES : [value, ...ZONES];
  return <Select className="mono" value={value} onChange={onChange} ariaLabel={t("sched.zone")} options={zones.map((z) => ({ value: z, label: z }))} />;
}

const NO_PRESET = "";
const NO_PROJECT = "";
/** The folder a schedule was given before it could have a project. */
const OWN_FOLDER = "folder:";

/** A new schedule, or what the page itself does not show of one: name, preset and project. */
function ScheduleDialog({ schedule, onClose, onSaved }: { schedule?: Schedule; onClose: () => void; onSaved: (s: Schedule) => void }) {
  const { t } = useI18n();
  const all = usePresets();
  const [name, setName] = useState(schedule?.name ?? "");
  const [prompt, setPrompt] = useState("");
  const [preset, setPreset] = useState(schedule?.preset_id ?? NO_PRESET);
  const projectList = useResource(() => projects.list());
  const folder = schedule?.workspace_root;
  const [project, setProject] = useState(schedule?.project_id ?? (folder ? OWN_FOLDER : NO_PROJECT));
  const gone = schedule?.project_id && projectList.data && !projectList.data.some((p) => p.id === schedule.project_id);
  const [model, setModel] = useState(modelChoice(schedule));
  const [driver, setDriver] = useState<string | null>(schedule?.driver ?? null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const submit = async () => {
    setBusy(true);
    setError(null);
    const about: ScheduleInput = {
      name,
      ...model,
      driver,
      // An agent replaces the preset.
      preset_id: driver ? null : preset || null,
      project_id: project === OWN_FOLDER ? null : project || null, workspace_root: project === OWN_FOLDER ? folder : null };
    try {
      onSaved(
        schedule
          ? await schedules.update(schedule.id, about)
          : await schedules.create({ ...about, prompt, cron_expr: "30 8 * * 1-5", timezone: Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC", tool_policy: "read_only", max_turns: 10, max_budget_usd: 0.5 }),
      );
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
    }
  };
  return (
    <AuDialog
      icon={<ClockIcon size={18} />}
      title={schedule ? t("sched.editTitle") : t("sched.new")}
      sub={t("sched.dialogSub")}
      submitLabel={schedule ? t("common.save") : t("sched.create")}
      onClose={onClose}
      onSubmit={submit}
      busy={busy}
      error={error}
      disabled={!name.trim() || (!schedule && !prompt.trim())}
    >
      <div className="au-grid two">
        <AuField label={t("sched.name")}>
          <AuInput mono={false} autoFocus label={t("sched.name")} value={name} onChange={setName} />
        </AuField>
        <AuField label={t("sched.preset")}>
          <Select value={driver ? NO_PRESET : preset} disabled={!!driver} onChange={setPreset} ariaLabel={t("sched.preset")} options={[{ value: NO_PRESET, label: t("auto.default") }, ...(all.data ?? []).map((p) => ({ value: p.id, label: p.name }))]} />
        </AuField>
      </div>
      {!schedule && (
        <AuField label={t("sched.prompt")}>
          <textarea className="au-text" rows={3} aria-label={t("sched.prompt")} placeholder={t("sched.promptHint")} value={prompt} onChange={(e) => setPrompt(e.target.value)} />
        </AuField>
      )}
      <AuField label={t("sched.project")}>
        <Select
          value={project}
          onChange={setProject}
          ariaLabel={t("sched.project")}
          options={[
            { value: NO_PROJECT, label: t("auto.none") },
            ...(folder ? [{ value: OWN_FOLDER, label: folder }] : []),
            ...(gone && schedule.project_id ? [{ value: schedule.project_id, label: t("sched.projectGone") }] : []),
            ...(projectList.data ?? []).map((p) => ({ value: p.id, label: p.name })),
          ]}
        />
      </AuField>
      <ModelFields value={model} onChange={setModel} driver={driver} onDriver={setDriver} />
    </AuDialog>
  );
}
