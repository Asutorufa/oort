// The dialog that creates a schedule, or edits what the schedule page does not show of one
// (name, preset, project, model). A draft (#258, "Turn into routine") prefills a new one.
import { useState } from "react";
import { errorText, projects } from "../../api";
import { schedules, type NotifyPolicy, type Schedule, type ScheduleDraft, type ScheduleInput } from "../../api/automation";
import { ClockIcon } from "../../brand/Icons";
import { SegmentedControl, Select } from "../../components/ui";
import { useResource } from "../../hooks/useResource";
import { useI18n } from "../../i18n";
import { AuDialog, AuField, AuInput, usePresets } from "./kit";
import { ModelFields, modelChoice } from "./ModelFields";

const NO_PRESET = "";
const NO_PROJECT = "";
/** The folder a schedule was given before it could have a project (or the chat's own folder). */
const OWN_FOLDER = "folder:";
const DEFAULT_CRON = "30 8 * * 1-5";

export const NOTIFY_POLICIES: NotifyPolicy[] = ["always", "only_on_change", "silent"];

/** Every time / only on change / never, with the line that says what it means. */
export function NotifyPolicyField({ value, onChange, size }: { value: NotifyPolicy; onChange: (v: NotifyPolicy) => void; size?: "sm" | "md" }) {
  const { t } = useI18n();
  return (
    <AuField label={t("sched.notify")}>
      <SegmentedControl<NotifyPolicy>
        full
        size={size}
        value={value}
        ariaLabel={t("sched.notify")}
        options={NOTIFY_POLICIES.map((p) => ({ value: p, label: t(`sched.notify.${p}`) }))}
        onChange={onChange}
      />
      <span className="au-muted au-hint">{t(`sched.notifyHint.${value}`)}</span>
    </AuField>
  );
}

export function ScheduleDialog({
  schedule,
  draft,
  onClose,
  onSaved,
}: {
  schedule?: Schedule;
  /** A new schedule's starting point. */
  draft?: ScheduleDraft;
  onClose: () => void;
  onSaved: (s: Schedule) => void;
}) {
  const { t } = useI18n();
  const all = usePresets();
  const from = schedule ?? draft;
  const [name, setName] = useState(from?.name ?? "");
  const [prompt, setPrompt] = useState(draft?.prompt ?? "");
  const [cron, setCron] = useState(draft?.cron_expr ?? DEFAULT_CRON);
  const [notify, setNotify] = useState<NotifyPolicy>(from?.notify_policy ?? "always");
  const [sessionMode, setSessionMode] = useState(draft?.session_mode ?? "new_session");
  const [preset, setPreset] = useState(from?.preset_id ?? NO_PRESET);
  const projectList = useResource(() => projects.list());
  const folder = from?.workspace_root;
  const [project, setProject] = useState(from?.project_id ?? (folder ? OWN_FOLDER : NO_PROJECT));
  const gone = schedule?.project_id && projectList.data && !projectList.data.some((p) => p.id === schedule.project_id);
  const [model, setModel] = useState(modelChoice(from));
  const [driver, setDriver] = useState<string | null>(schedule?.driver ?? null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const changeNotify = (v: NotifyPolicy) => {
    setNotify(v);
    // Telling changes apart needs the previous run's answer: one session goes on.
    if (!schedule) setSessionMode(v === "only_on_change" ? "reuse_session" : (draft?.session_mode ?? "new_session"));
  };
  const submit = async () => {
    setBusy(true);
    setError(null);
    const about: ScheduleInput = {
      name,
      ...model,
      driver,
      notify_policy: notify,
      // An agent replaces the preset.
      preset_id: driver ? null : preset || null,
      project_id: project === OWN_FOLDER ? null : project || null,
      workspace_root: project === OWN_FOLDER ? folder : null,
    };
    try {
      onSaved(
        schedule
          ? await schedules.update(schedule.id, about)
          : await schedules.create({
              ...about,
              prompt,
              cron_expr: cron.trim() || DEFAULT_CRON,
              session_mode: sessionMode,
              timezone: Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC",
              tool_policy: "read_only",
              max_turns: 10,
              max_budget_usd: 0.5,
            }),
      );
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
    }
  };
  return (
    <AuDialog
      icon={<ClockIcon size={18} />}
      title={schedule ? t("sched.editTitle") : draft ? t("sched.fromChatTitle") : t("sched.new")}
      sub={draft ? t("sched.fromChatSub") : t("sched.dialogSub")}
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
        <>
          <AuField label={t("sched.prompt")}>
            <textarea className="au-text" rows={draft ? 5 : 3} aria-label={t("sched.prompt")} placeholder={t("sched.promptHint")} value={prompt} onChange={(e) => setPrompt(e.target.value)} />
          </AuField>
          <AuField label={t("sched.cron")}>
            <AuInput label={t("sched.cron")} value={cron} onChange={setCron} />
          </AuField>
        </>
      )}
      <NotifyPolicyField value={notify} onChange={changeNotify} />
      {!schedule && notify === "only_on_change" && sessionMode === "reuse_session" && <span className="au-muted au-hint">{t("sched.reuseForChanges")}</span>}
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
