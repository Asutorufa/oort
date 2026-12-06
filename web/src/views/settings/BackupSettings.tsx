/** Settings → General: configuration backup & restore (#72). */
import { useRef, useState } from "react";
import { configBackup, errorText } from "../../api";
import type { ConfigImportReport, ConflictStrategy, ImportAction } from "../../api/types";
import { DownloadIcon, Spinner } from "../../brand/Icons";
import { useToast } from "../../components/common/Toast";
import { download } from "../../components/chat/ExportDialog";
import { SegmentedControl, Switch } from "../../components/ui";
import { useT, type Key } from "../../i18n";

interface Picked {
  name: string;
  size: number;
  text: string;
  version: number | null;
  secrets: boolean;
}

const fmtSize = (n: number) => (n < 1024 ? `${n} B` : n < 1024 * 1024 ? `${(n / 1024).toFixed(1)} KB` : `${(n / 1024 / 1024).toFixed(1)} MB`);

const ACTION_KEY: Record<ImportAction, Key> = {
  create: "backup.action.create",
  update: "backup.action.update",
  skip: "backup.action.skip",
};

export function BackupSettings() {
  const t = useT();
  const toast = useToast();
  const [includeMemories, setMemories] = useState(true);
  const [includeSecrets, setSecrets] = useState(false);
  const [strategy, setStrategy] = useState<ConflictStrategy>("skip");
  const [file, setFile] = useState<Picked | null>(null);
  const [preview, setPreview] = useState<ConfigImportReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const input = useRef<HTMLInputElement>(null);

  const runPreview = async (text: string, s: ConflictStrategy) => {
    setBusy(true);
    setError(null);
    try {
      setPreview(await configBackup.import(text, s, true));
    } catch (e) {
      setPreview(null);
      setError(t("backup.invalid", { error: errorText(e) }));
    } finally {
      setBusy(false);
    }
  };

  const onPick = async (f: File | undefined) => {
    if (!f) return;
    const text = await f.text();
    let version: number | null = null;
    let secrets = false;
    try {
      const json = JSON.parse(text) as { schema_version?: number; includes_secrets?: boolean };
      version = typeof json.schema_version === "number" ? json.schema_version : null;
      secrets = !!json.includes_secrets;
    } catch {
      /* the server reports what is wrong */
    }
    setFile({ name: f.name, size: f.size, text, version, secrets });
    await runPreview(text, strategy);
  };

  const onStrategy = (s: ConflictStrategy) => {
    setStrategy(s);
    if (file) void runPreview(file.text, s);
  };

  const apply = async () => {
    if (!file) return;
    setBusy(true);
    try {
      const r = await configBackup.import(file.text, strategy, false);
      toast(t("backup.applied", r.counts));
      setFile(null);
      setPreview(null);
      if (input.current) input.current.value = "";
    } catch (e) {
      setError(t("backup.invalid", { error: errorText(e) }));
    } finally {
      setBusy(false);
    }
  };

  const changes = preview ? preview.counts.created + preview.counts.updated : 0;

  return (
    <section className="backup" aria-labelledby="backup-heading">
      <div className="voice-section-head" id="backup-heading">
        {t("backup.heading")}
      </div>
      <p className="backup-desc">{t("backup.desc")}</p>

      <div className="backup-card">
        <div className="backup-card-head">
          <div>
            <h3 className="backup-card-title">{t("backup.export")}</h3>
            <p className="backup-card-desc">{t("backup.export.desc")}</p>
          </div>
          <span className="backup-chip">schema_version: 1</span>
        </div>
        <div className="backup-toggles">
          <div className="backup-toggle">
            <div className="backup-toggle-text">
              <div className="backup-toggle-title">{t("backup.memories")}</div>
              <div className="backup-toggle-hint">{t("backup.memories.desc")}</div>
            </div>
            <Switch checked={includeMemories} onChange={setMemories} ariaLabel={t("backup.memories")} />
          </div>
          <div className="backup-toggle">
            <div className="backup-toggle-text">
              <div className="backup-toggle-title">{t("backup.secrets")}</div>
              <div className="backup-toggle-hint">{t("backup.secrets.desc")}</div>
            </div>
            <Switch checked={includeSecrets} onChange={setSecrets} ariaLabel={t("backup.secrets")} />
          </div>
        </div>
        {includeSecrets && <p className="backup-warn">{t("backup.secrets.warn")}</p>}
        <div className="backup-card-foot">
          <code className="backup-endpoint">GET {configBackup.exportUrl({ includeSecrets, includeMemories })}</code>
          <button type="button" className="btn primary" onClick={() => download(configBackup.exportUrl({ includeSecrets, includeMemories }))}>
            <DownloadIcon size={13} />
            {t("backup.export")}
          </button>
        </div>
      </div>

      <div className="backup-card">
        <div className="backup-card-head">
          <div>
            <h3 className="backup-card-title">{t("backup.import")}</h3>
            <p className="backup-card-desc">{t("backup.import.desc")}</p>
          </div>
          <SegmentedControl<ConflictStrategy>
            ariaLabel={t("backup.strategy")}
            value={strategy}
            onChange={onStrategy}
            options={[
              { value: "skip", label: t("backup.strategy.skip") },
              { value: "overwrite", label: t("backup.strategy.overwrite") },
              { value: "rename", label: t("backup.strategy.rename") },
            ]}
          />
        </div>

        <div className="backup-file">
          <div className="backup-file-text">
            <div className="backup-file-name">{file?.name ?? t("backup.noFile")}</div>
            {file && (
              <div className="backup-file-meta">
                {t("backup.fileMeta", {
                  size: fmtSize(file.size),
                  version: file.version ?? "?",
                  secrets: t(file.secrets ? "backup.secretsIncluded" : "backup.secretsMasked"),
                })}
              </div>
            )}
          </div>
          <input
            ref={input}
            type="file"
            accept="application/json,.json"
            hidden
            onChange={(e) => void onPick(e.target.files?.[0])}
          />
          <button type="button" className="btn" onClick={() => input.current?.click()}>
            {t("backup.choose")}
          </button>
        </div>

        {error && <p className="backup-error">{error}</p>}

        {preview && (
          <div className="backup-preview">
            <div className="backup-preview-head">
              <span className="backup-preview-title">{t("backup.preview")}</span>
              <div className="backup-counts">
                <span className="is-create">{t("backup.created", { count: preview.counts.created })}</span>
                <span className="is-update">{t("backup.updated", { count: preview.counts.updated })}</span>
                <span className="is-skip">{t("backup.skipped", { count: preview.counts.skipped })}</span>
              </div>
            </div>
            {preview.items.length === 0 ? (
              <p className="backup-empty">{t("backup.nothing")}</p>
            ) : (
              <ul className="backup-items">
                {preview.items.map((it, i) => (
                  <li key={i} className="backup-item">
                    <span className="backup-item-name">
                      {t(`backup.kind.${it.kind}` as Key)} · {it.name}
                      {it.note && <span className="backup-item-note"> — {it.note}</span>}
                    </span>
                    <span className={`backup-item-action is-${it.action}`}>{t(ACTION_KEY[it.action])}</span>
                  </li>
                ))}
              </ul>
            )}
          </div>
        )}

        <div className="backup-card-foot">
          <span className="backup-note">{t("backup.transactional")}</span>
          <button type="button" className="btn primary" disabled={!preview || changes === 0 || busy} onClick={() => void apply()}>
            {busy && <Spinner size={12} />}
            {t("backup.apply")}
          </button>
        </div>
      </div>
    </section>
  );
}
