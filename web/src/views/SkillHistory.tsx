import { AnimatePresence } from "motion/react";
import { useState } from "react";
import { errorText, skills } from "../api";
import type { SkillVersion } from "../api/types";
import { RefreshIcon } from "../brand/Icons";
import { ConfirmModal, ErrorBar, fmtTime } from "../components/common";
import { Toggle } from "../components/forms";
import { navigate } from "../hooks/useHashRoute";
import { useResource } from "../hooks/useResource";
import { useT } from "../i18n";
import { DiffView } from "../widgets/ApprovalDiff";

/** The versions of an app skill, newest first; an old one can be saved again (#265). */
export function SkillHistory({ id, onRestored }: { id: string; onRestored: () => Promise<void> }) {
  const t = useT();
  const versions = useResource(() => skills.versions(id));
  const [restoring, setRestoring] = useState<SkillVersion | null>(null);
  const [error, setError] = useState<string | null>(null);

  const restore = async () => {
    if (!restoring) return;
    setRestoring(null);
    try {
      await skills.restore(id, restoring.version);
      await Promise.all([versions.reload(), onRestored()]);
    } catch (e) {
      setError(errorText(e));
    }
  };

  return (
    <div className="skill-history">
      <ErrorBar error={error ?? versions.error} onDismiss={error ? () => setError(null) : undefined} />
      {versions.data?.length === 1 && <div className="note">{t("skills.historyNone")}</div>}
      {versions.data?.map((v) => (
        <section key={v.version} className="skill-version">
          <div className="row">
            <b>{t("skills.version", { version: v.version })}</b>
            {v.current && <span className="pill ok">{t("skills.current")}</span>}
            <span className="muted">
              {t(v.author === "agent" ? "skills.byAgent" : "skills.byUser")} · {fmtTime(v.saved_at)}
            </span>
            <span className="spacer" />
            {v.session_id && (
              <button type="button" className="text-btn" onClick={() => navigate("chat", v.session_id!)}>
                {t("skills.openChat")}
              </button>
            )}
            {!v.current && (
              <button type="button" className="btn small" disabled={!v.restore_diff} onClick={() => setRestoring(v)}>
                {t("skills.restore")}
              </button>
            )}
          </div>
          {v.diff ? (
            <details>
              <summary>{t("skills.showChanges")}</summary>
              <DiffView diff={v.diff} />
            </details>
          ) : (
            versions.data!.length > 1 && <span className="muted">{t("skills.firstVersion")}</span>
          )}
        </section>
      ))}
      <AnimatePresence>
        {restoring && (
          <ConfirmModal
            key="restore"
            title={t("skills.restoreTitle", { version: restoring.version })}
            body={
              <>
                <p>{t("skills.restoreBody")}</p>
                <DiffView diff={restoring.restore_diff ?? ""} />
              </>
            }
            danger={false}
            icon={<RefreshIcon size={16} />}
            cancelLabel={t("common.cancel")}
            confirmLabel={t("skills.restore")}
            onConfirm={restore}
            onClose={() => setRestoring(null)}
          />
        )}
      </AnimatePresence>
    </div>
  );
}

/** Whether new chats are told to propose skill improvements on their own. */
export function SkillSuggestToggle() {
  const t = useT();
  const settings = useResource(skills.settings);
  const [error, setError] = useState<string | null>(null);
  const change = async (suggest_updates: boolean) => {
    try {
      await skills.saveSettings({ suggest_updates });
      setError(null);
    } catch (e) {
      setError(errorText(e));
    }
    await settings.reload();
  };
  return (
    <div className="skill-suggest">
      <ErrorBar error={error ?? settings.error} />
      <Toggle
        checked={settings.data?.suggest_updates ?? true}
        disabled={!settings.data}
        onChange={(v) => void change(v)}
        label={t("skills.suggest")}
        description={t("skills.suggestHint")}
      />
    </div>
  );
}
