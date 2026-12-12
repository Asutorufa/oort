import { useState, type DragEvent, type KeyboardEvent } from "react";
import { ArrowDownIcon, ArrowUpIcon, CheckIcon, GripIcon, MinusIcon, PencilIcon, PlusIcon, TrashIcon } from "../../../brand/Icons";
import { useT } from "../../../i18n";
import type { ProposedStep, StepChange } from "../../../lib/plan";
import { Inline } from "../../../widgets/Inline";
import { Checkbox } from "../../ui";

const DRAG_TYPE = "application/x-oort-plan-step";

const fileName = (path: string) => path.split("/").filter(Boolean).pop() ?? path;

export function FileChip({ path, added, onOpen }: { path: string; added?: boolean; onOpen: (path: string) => void }) {
  return (
    <button type="button" className={`plan-chip mono ${added ? "accent" : ""}`} title={path} onClick={() => onOpen(path)}>
      {added && <PlusIcon size={11} />}
      {fileName(path)}
    </button>
  );
}

/** What the user may do to a step while the plan waits for its review. */
export interface StepEditing {
  index: number;
  count: number;
  /** Added by the user, so it can be taken out again. */
  own: boolean;
  onChange: (step: ProposedStep) => void;
  onSkip: (skip: boolean) => void;
  onNote: (note: string) => void;
  onMove: (to: number) => void;
  /** Step `id` was dragged onto this one. */
  onDropStep: (id: string) => void;
  onRemove: () => void;
}

export function PlanStepRow({
  step,
  number,
  skipped,
  note = "",
  change,
  showBefore,
  editing,
  onOpenFile,
}: {
  step: ProposedStep;
  number: number;
  skipped: boolean;
  note?: string;
  change?: StepChange;
  /** Show what the step said in the version before. */
  showBefore?: boolean;
  editing?: StepEditing;
  onOpenFile: (path: string) => void;
}) {
  const t = useT();
  const [form, setForm] = useState(!step.title && !!editing);
  const [noteOpen, setNoteOpen] = useState(false);
  const [drag, setDrag] = useState<"none" | "source" | "target">("none");
  const before = showBefore ? change?.before : undefined;
  const noting = !!editing && (noteOpen || note !== "");

  const onGripKey = (e: KeyboardEvent) => {
    const dir = e.key === "ArrowUp" ? -1 : e.key === "ArrowDown" ? 1 : 0;
    if (!dir || !editing) return;
    e.preventDefault();
    editing.onMove(editing.index + dir);
  };
  const dropProps = editing && {
    onDragOver: (e: DragEvent) => {
      if (!e.dataTransfer.types.includes(DRAG_TYPE)) return;
      e.preventDefault();
      if (drag === "none") setDrag("target");
    },
    onDragLeave: () => drag === "target" && setDrag("none"),
    onDrop: (e: DragEvent) => {
      setDrag("none");
      const from = e.dataTransfer.getData(DRAG_TYPE);
      if (!from) return;
      e.preventDefault();
      editing.onDropStep(from);
    },
  };

  return (
    <li className={`plan-row ${skipped ? "skipped" : ""} ${change ? "changed" : ""} ${noting ? "noted" : ""} ${drag}`} {...dropProps}>
      {editing && (
        <button
          type="button"
          className="plan-grip"
          draggable
          aria-label={t("plan.moveStep", { n: number })}
          title={t("plan.moveHint")}
          onKeyDown={onGripKey}
          onDragStart={(e) => {
            e.dataTransfer.setData(DRAG_TYPE, step.id);
            e.dataTransfer.effectAllowed = "move";
            setDrag("source");
          }}
          onDragEnd={() => setDrag("none")}
        >
          <GripIcon size={14} />
        </button>
      )}
      {editing && <Checkbox checked={!skipped} onChange={(on) => editing.onSkip(!on)} ariaLabel={t("plan.includeStep", { n: number })} className="plan-check" />}
      <div className="plan-row-main">
        {form && editing ? (
          <div className="plan-step-form">
            <input autoFocus value={step.title} placeholder={t("plan.stepTitle")} aria-label={t("plan.stepTitle")} onChange={(e) => editing.onChange({ ...step, title: e.target.value })} />
            <textarea
              rows={2}
              value={step.description ?? ""}
              placeholder={t("plan.stepDescription")}
              aria-label={t("plan.stepDescription")}
              onChange={(e) => editing.onChange({ ...step, description: e.target.value })}
            />
            <div className="row">
              <button type="button" className="btn small" disabled={!step.title.trim()} onClick={() => setForm(false)}>
                <CheckIcon size={12} />
                {t("plan.doneEditing")}
              </button>
              {editing.own && (
                <button type="button" className="btn ghost small" onClick={editing.onRemove}>
                  <TrashIcon size={12} />
                  {t("plan.removeStep")}
                </button>
              )}
            </div>
          </div>
        ) : (
          <>
            <div className="plan-row-head">
              <span className="plan-row-title">
                {number}. <Inline text={step.title} />
              </span>
              {change && <span className="plan-pill-s accent">{t(change.kind === "added" ? "plan.added" : "plan.revised")}</span>}
              {step.optional && <span className="plan-pill-s">{t("plan.optional")}</span>}
              <span className="spacer" />
              {skipped && <span className="plan-pill-s">{t("plan.skipped")}</span>}
              {editing && !skipped && note !== "" && <span className="plan-pill-s accent">{t("plan.notes", { count: 1 })}</span>}
              {editing && !skipped && (
                <span className="plan-row-tools">
                  {!noting && (
                    <button type="button" className="plan-tool" onClick={() => setNoteOpen(true)}>
                      {t("plan.addNote")}
                    </button>
                  )}
                  <button type="button" className="plan-tool icon" aria-label={t("plan.editStep", { n: number })} title={t("plan.editStep", { n: number })} onClick={() => setForm(true)}>
                    <PencilIcon size={12} />
                  </button>
                  <span className="plan-move">
                    <button type="button" className="plan-tool icon" disabled={editing.index === 0} aria-label={t("plan.moveUp")} title={t("plan.moveUp")} onClick={() => editing.onMove(editing.index - 1)}>
                      <ArrowUpIcon size={12} />
                    </button>
                    <button
                      type="button"
                      className="plan-tool icon"
                      disabled={editing.index === editing.count - 1}
                      aria-label={t("plan.moveDown")}
                      title={t("plan.moveDown")}
                      onClick={() => editing.onMove(editing.index + 1)}
                    >
                      <ArrowDownIcon size={12} />
                    </button>
                  </span>
                </span>
              )}
            </div>
            {before && before.title !== step.title && <del className="plan-before">{before.title}</del>}
            {!skipped && step.description && <p className="plan-row-text"><Inline text={step.description} /></p>}
            {before?.description && before.description !== step.description && <del className="plan-before">{before.description}</del>}
            {!skipped && ((step.files?.length ?? 0) > 0 || step.verification) && (
              <div className="plan-chips">
                {step.files?.map((f) => <FileChip key={f} path={f} added={change?.newFiles.includes(f)} onOpen={onOpenFile} />)}
                {step.verification && (
                  <span className="plan-chip mono verify" title={t("plan.verifyStep")}>
                    {step.verification}
                  </span>
                )}
              </div>
            )}
            {change?.note && (
              <div className="plan-note done">
                <CheckIcon size={13} />
                <span>
                  <b>{t("plan.fromNote")}</b> {change.note}
                </span>
              </div>
            )}
          </>
        )}
        {noting && !skipped && (
          <label className="plan-note">
            <PencilIcon size={13} />
            <textarea
              // Only when it was just asked for, not when a draft comes back.
              autoFocus={noteOpen && note === ""}
              rows={1}
              value={note}
              placeholder={t("plan.notePlaceholder")}
              aria-label={t("plan.noteFor", { n: number })}
              onChange={(e) => editing.onNote(e.target.value)}
              onBlur={() => note.trim() === "" && setNoteOpen(false)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                  e.preventDefault();
                  e.currentTarget.blur();
                }
              }}
            />
          </label>
        )}
        {!editing && note && (
          <div className="plan-note done">
            <PencilIcon size={13} />
            <span>{note}</span>
          </div>
        )}
      </div>
    </li>
  );
}

/** A step the new version left out. */
export function RemovedStepRow({ step, version }: { step: ProposedStep; version: number }) {
  const t = useT();
  return (
    <li className="plan-row removed">
      <MinusIcon size={13} />
      <span className="plan-row-title">{step.title}</span>
      <span className="spacer" />
      <span className="plan-pill-s">{t("plan.removedIn", { version })}</span>
    </li>
  );
}
