import { AnimatePresence, motion } from "motion/react";
import { useEffect, useState } from "react";
import { errorText, sessions } from "../../api";
import type { AcpSessionView, GoalAction, GoalStatus } from "../../api/acp";
import {
  AlertIcon,
  ChevronDown,
  PauseIcon,
  PencilIcon,
  PlayIcon,
  PlusIcon,
  RefreshIcon,
  Spinner,
  TrashIcon,
  XIcon,
} from "../../brand/Icons";
import { useT } from "../../i18n";
import { unfold } from "../../lib/motion";
import { canShowGoalUi, goalSupportsAction } from "../../lib/sessionGoal";
import { BottomSheet } from "./BottomSheet";

export interface SessionGoalBarProps {
  sessionId: string;
  acp: AcpSessionView | null | undefined;
  isPhone: boolean;
  onUpdated: () => Promise<void> | void;
}

type VisualStatus = GoalStatus | "empty";

function statusTone(status: VisualStatus): "empty" | "active" | "paused" | "completed" | "cancelled" {
  switch (status) {
    case "active":
      return "active";
    case "paused":
      return "paused";
    case "completed":
      return "completed";
    case "cancelled":
      return "cancelled";
    default:
      return "empty";
  }
}

function statusKey(status: VisualStatus) {
  switch (status) {
    case "active":
      return "goal.status.active" as const;
    case "paused":
      return "goal.status.paused" as const;
    case "completed":
      return "goal.status.completed" as const;
    case "cancelled":
      return "goal.status.cancelled" as const;
    case "other":
      return "goal.status.other" as const;
    default:
      return "goal.status.empty" as const;
  }
}

/**
 * Capability-driven Session Goal UI (#176).
 *
 * Renders a slim glanceable bar below the chat header on desktop (with a toggleable elevated
 * detail/editor card) and a compact tappable pill + `BottomSheet` overlay on mobile.
 * Visibility and controls are strictly gated on `session.acp.goal_capability` and `session.acp.goal`.
 */
export function SessionGoalBar({ sessionId, acp, isPhone, onUpdated }: SessionGoalBarProps) {
  const t = useT();
  const [expanded, setExpanded] = useState(false);
  const [editing, setEditing] = useState(false);
  const [sheetOpen, setSheetOpen] = useState(false);
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [lastAction, setLastAction] = useState<GoalAction | null>(null);

  const goal = acp?.goal ?? null;
  const visible = canShowGoalUi(acp);

  useEffect(() => {
    if (!editing) {
      setDraft(goal?.objective ?? "");
    }
  }, [goal?.objective, editing]);

  if (!visible) return null;

  const canSet = goalSupportsAction(acp, "set");
  const canPause = goalSupportsAction(acp, "pause");
  const canResume = goalSupportsAction(acp, "resume");
  const canClear = goalSupportsAction(acp, "clear");

  const visualStatus: VisualStatus = goal ? goal.status : "empty";
  const tone = statusTone(visualStatus);
  const label = t(statusKey(visualStatus));

  const runAction = async (action: GoalAction) => {
    setBusy(true);
    setError(null);
    setLastAction(action);
    try {
      await sessions.controlAcpGoal(sessionId, action);
      if (action.action === "set") {
        setEditing(false);
      } else if (action.action === "clear") {
        setEditing(false);
        setDraft("");
      }
      await onUpdated();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const openEditor = () => {
    setDraft(goal?.objective ?? "");
    setError(null);
    setEditing(true);
    if (isPhone) {
      setSheetOpen(true);
    } else {
      setExpanded(true);
    }
  };

  const saveDraft = () => {
    const objective = draft.trim();
    if (!objective || busy) return;
    void runAction({ action: "set", objective });
  };

  const showPause = Boolean(goal && goal.status === "active" && canPause);
  const showResume = Boolean(goal && goal.status === "paused" && canResume);
  const showClear = Boolean(goal && canClear);

  const errorBanner = error && (
    <div className="goal-error" role="alert">
      <AlertIcon size={13} />
      <span className="goal-error-text">{error}</span>
      {lastAction && (
        <button type="button" className="btn small ghost" disabled={busy} onClick={() => void runAction(lastAction)}>
          <RefreshIcon size={12} />
          <span>{t("goal.retry")}</span>
        </button>
      )}
      <button type="button" className="btn small ghost icon" aria-label={t("common.close")} onClick={() => setError(null)}>
        <XIcon size={12} />
      </button>
    </div>
  );

  // Mobile: compact tappable pill under header → BottomSheet overlay
  if (isPhone) {
    return (
      <>
        <div className="goal-mobile-wrap">
          <button
            type="button"
            className={`goal-mobile-pill ${tone}`}
            onClick={() => {
              setDraft(goal?.objective ?? "");
              setEditing(!goal && canSet);
              setSheetOpen(true);
            }}
            aria-haspopup="dialog"
            aria-expanded={sheetOpen}
          >
            <span className={`goal-status-badge ${tone}`}>
              <span className="goal-dot" />
              <span>{label}</span>
            </span>
            <span className={`goal-mobile-text ${goal ? "" : "empty"}`}>
              {goal ? goal.objective : canSet ? `+ ${t("goal.set")}` : t("goal.empty")}
            </span>
            <span className="goal-chevron" aria-hidden="true"><ChevronDown size={13} /></span>
          </button>
        </div>

        <BottomSheet
          open={sheetOpen}
          onClose={() => {
            setSheetOpen(false);
            setEditing(false);
          }}
          title={t("goal.title")}
          badge={
            <span className={`goal-status-badge ${tone}`}>
              <span className="goal-dot" />
              <span>{label}</span>
            </span>
          }
        >
          <div className="goal-sheet-body">
            {errorBanner}

            {goal?.progress && (
              <div className="goal-progress-box">
                <div className="goal-section-label">
                  <span>{t("goal.progress")}</span>
                  <span className="goal-wire-tag mono">thread/goal/updated</span>
                </div>
                <p className="goal-progress-full">{goal.progress}</p>
              </div>
            )}

            {editing && canSet ? (
              <div className="goal-editor">
                <label className="goal-section-label" htmlFor={`goal-mobile-input-${sessionId}`}>
                  {t("goal.objective")}
                </label>
                <textarea
                  id={`goal-mobile-input-${sessionId}`}
                  className="goal-textarea"
                  rows={4}
                  value={draft}
                  disabled={busy}
                  placeholder={t("goal.objectivePlaceholder")}
                  onChange={(e) => setDraft(e.target.value)}
                />
                <div className="goal-editor-actions">
                  <button
                    type="button"
                    className="primary small"
                    disabled={busy || !draft.trim()}
                    onClick={saveDraft}
                  >
                    {busy && <Spinner size={12} />}
                    <span>{busy ? t("goal.saving") : t("goal.save")}</span>
                  </button>
                  <button
                    type="button"
                    className="ghost small"
                    disabled={busy}
                    onClick={() => {
                      setEditing(false);
                      setDraft(goal?.objective ?? "");
                    }}
                  >
                    {t("common.cancel")}
                  </button>
                </div>
              </div>
            ) : (
              <div className="goal-objective-box">
                <div className="goal-section-label">{t("goal.objective")}</div>
                {goal ? (
                  <p className="goal-objective-full">{goal.objective}</p>
                ) : (
                  <p className="goal-empty-hint">{t("goal.emptyHint")}</p>
                )}
              </div>
            )}

            <div className="goal-lifecycle-row">
              {canSet && !editing && (
                <button type="button" className="btn small" disabled={busy} onClick={() => setEditing(true)}>
                  {goal ? <PencilIcon size={12} /> : <PlusIcon size={12} />}
                  <span>{goal ? t("goal.edit") : t("goal.set")}</span>
                </button>
              )}
              {showPause && (
                <button type="button" className="btn small" disabled={busy} onClick={() => void runAction({ action: "pause" })}>
                  <PauseIcon size={12} />
                  <span>{t("goal.pause")}</span>
                </button>
              )}
              {showResume && (
                <button type="button" className="btn small" disabled={busy} onClick={() => void runAction({ action: "resume" })}>
                  <PlayIcon size={12} />
                  <span>{t("goal.resume")}</span>
                </button>
              )}
              {showClear && (
                <button
                  type="button"
                  className="btn small goal-danger-btn"
                  disabled={busy}
                  onClick={() => void runAction({ action: "clear" })}
                >
                  <TrashIcon size={12} />
                  <span>{t("goal.clear")}</span>
                </button>
              )}
            </div>
          </div>
        </BottomSheet>
      </>
    );
  }

  // Desktop: slim glanceable bar below chat header + toggleable elevated inspector card
  return (
    <div className="goal-region">
      <div className={`goal-bar ${tone} ${expanded ? "expanded" : ""}`}>
        <span className={`goal-status-badge ${tone}`}>
          <span className="goal-dot" />
          <span>{label}</span>
        </span>

        {goal ? (
          <button
            type="button"
            className="goal-bar-summary"
            onClick={() => setExpanded((v) => !v)}
            aria-expanded={expanded}
            title={goal.objective}
          >
            <span className="goal-bar-objective">{goal.objective}</span>
            {goal.progress && (
              <span className="goal-bar-progress">
                <span className="goal-bar-sep" aria-hidden="true">
                  ·
                </span>
                <span className="goal-bar-progress-text">{goal.progress}</span>
              </span>
            )}
          </button>
        ) : (
          <div className="goal-bar-empty">
            <span className="goal-empty-label">{t("goal.empty")}</span>
            {canSet && (
              <button type="button" className="goal-set-trigger" disabled={busy} onClick={openEditor}>
                <PlusIcon size={12} />
                <span>{t("goal.set")}</span>
              </button>
            )}
          </div>
        )}

        <div className="goal-bar-actions">
          {busy && <Spinner size={12} />}
          {showPause && (
            <button
              type="button"
              className="goal-act-btn"
              disabled={busy}
              aria-label={t("goal.pause")}
              title={t("goal.pause")}
              onClick={() => void runAction({ action: "pause" })}
            >
              <PauseIcon size={12} />
              <span>{t("goal.pause")}</span>
            </button>
          )}
          {showResume && (
            <button
              type="button"
              className="goal-act-btn"
              disabled={busy}
              aria-label={t("goal.resume")}
              title={t("goal.resume")}
              onClick={() => void runAction({ action: "resume" })}
            >
              <PlayIcon size={12} />
              <span>{t("goal.resume")}</span>
            </button>
          )}
          {goal && canSet && (
            <button type="button" className="goal-act-btn" disabled={busy} aria-label={t("goal.edit")} title={t("goal.edit")} onClick={openEditor}>
              <PencilIcon size={12} />
              <span>{t("goal.edit")}</span>
            </button>
          )}
          {showClear && (
            <button
              type="button"
              className="goal-act-btn goal-danger-btn"
              disabled={busy}
              aria-label={t("goal.clear")}
              title={t("goal.clear")}
              onClick={() => void runAction({ action: "clear" })}
            >
              <TrashIcon size={12} />
              <span>{t("goal.clear")}</span>
            </button>
          )}
          <button
            type="button"
            className={`goal-act-btn goal-details-btn ${expanded ? "open" : ""}`}
            aria-expanded={expanded}
            aria-label={t("goal.details")}
            title={t("goal.details")}
            onClick={() => setExpanded((v) => !v)}
          >
            <span>{t("goal.details")}</span>
            <span className="goal-chevron" aria-hidden="true"><ChevronDown size={12} /></span>
          </button>
        </div>
      </div>

      {!expanded && errorBanner}

      <AnimatePresence initial={false}>
        {expanded && (
          <motion.section
            key="goal-card"
            className="goal-card"
            initial={{ opacity: 0, y: -4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: -4 }}
            transition={unfold}
            aria-label={t("goal.title")}
          >
            <div className="goal-card-head">
              <div className="goal-card-title-group">
                <span className="goal-card-title">{t("goal.title")}</span>
                <span className={`goal-status-badge ${tone}`}>
                  <span className="goal-dot" />
                  <span>{label}</span>
                </span>
                <span className="goal-wire-tag mono">thread/goal/updated</span>
              </div>
              <button
                type="button"
                className="btn ghost small icon"
                aria-label={t("common.close")}
                onClick={() => {
                  setExpanded(false);
                  setEditing(false);
                }}
              >
                <XIcon size={13} />
              </button>
            </div>

            {errorBanner}

            {editing && canSet ? (
              <div className="goal-editor">
                <label className="goal-section-label" htmlFor={`goal-desktop-input-${sessionId}`}>
                  {t("goal.objective")}
                </label>
                <textarea
                  id={`goal-desktop-input-${sessionId}`}
                  className="goal-textarea"
                  rows={3}
                  value={draft}
                  disabled={busy}
                  placeholder={t("goal.objectivePlaceholder")}
                  onChange={(e) => setDraft(e.target.value)}
                  onKeyDown={(e) => {
                    if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                      e.preventDefault();
                      saveDraft();
                    }
                  }}
                />
                <div className="goal-editor-actions">
                  <button
                    type="button"
                    className="primary small"
                    disabled={busy || !draft.trim()}
                    onClick={saveDraft}
                  >
                    {busy && <Spinner size={12} />}
                    <span>{busy ? t("goal.saving") : t("goal.save")}</span>
                  </button>
                  <button
                    type="button"
                    className="ghost small"
                    disabled={busy}
                    onClick={() => {
                      setEditing(false);
                      setDraft(goal?.objective ?? "");
                    }}
                  >
                    {t("common.cancel")}
                  </button>
                </div>
              </div>
            ) : (
              <div className="goal-card-body">
                <div className="goal-objective-box">
                  <div className="goal-section-label">{t("goal.objective")}</div>
                  {goal ? (
                    <p className="goal-objective-full">{goal.objective}</p>
                  ) : (
                    <p className="goal-empty-hint">{t("goal.emptyHint")}</p>
                  )}
                </div>

                {goal?.progress && (
                  <div className="goal-progress-box">
                    <div className="goal-section-label">{t("goal.progress")}</div>
                    <p className="goal-progress-full">{goal.progress}</p>
                  </div>
                )}
              </div>
            )}

            <div className="goal-card-foot">
              {canSet && !editing && (
                <button type="button" className="btn small" disabled={busy} onClick={openEditor}>
                  {goal ? <PencilIcon size={12} /> : <PlusIcon size={12} />}
                  <span>
                    {!goal
                      ? t("goal.set")
                      : goal.status === "completed" || goal.status === "cancelled"
                        ? t("goal.setNew")
                        : t("goal.edit")}
                  </span>
                </button>
              )}
              {showPause && (
                <button type="button" className="btn small" disabled={busy} onClick={() => void runAction({ action: "pause" })}>
                  <PauseIcon size={12} />
                  <span>{t("goal.pause")}</span>
                </button>
              )}
              {showResume && (
                <button type="button" className="btn small" disabled={busy} onClick={() => void runAction({ action: "resume" })}>
                  <PlayIcon size={12} />
                  <span>{t("goal.resume")}</span>
                </button>
              )}
              <span className="spacer" />
              {showClear && (
                <button
                  type="button"
                  className="btn small goal-danger-btn"
                  disabled={busy}
                  onClick={() => void runAction({ action: "clear" })}
                >
                  <TrashIcon size={12} />
                  <span>{t("goal.clear")}</span>
                </button>
              )}
            </div>
          </motion.section>
        )}
      </AnimatePresence>
    </div>
  );
}
