import { useEffect, useState } from "react";
import { projects } from "../../api";
import type { DiscoveredInstructionFile, DiscoveryReport, InstructionStatus } from "../../api/types";
import { PlusIcon, XIcon } from "../../brand/Icons";
import { useI18n, type Key } from "../../i18n";
import { Checkbox } from "../ui";

const STATUS_LABEL: Record<InstructionStatus, Key> = {
  frozen: "projects.statusFrozen",
  included: "projects.statusIncluded",
  deduplicated_symlink: "projects.statusDedupSymlink",
  deduplicated_content: "projects.statusDedupContent",
  excluded_read_only: "projects.statusExcludedReadOnly",
  excluded_disabled: "projects.statusExcludedDisabled",
  skipped_budget: "projects.statusSkippedBudget",
};

function statusTone(status: InstructionStatus): string {
  switch (status) {
    case "frozen":
      return "primary";
    case "included":
      return "ok";
    case "deduplicated_symlink":
    case "deduplicated_content":
      return "muted";
    case "skipped_budget":
      return "warn";
    default:
      return "ro";
  }
}

function formatKib(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  return `${(bytes / 1024).toFixed(1)} KiB`;
}

export function ProjectInstructionsCard({
  projectId,
  revision,
  autoLoad,
  loadFromReadOnly,
  instructionFiles,
  instructions,
  onAutoLoadChange,
  onLoadFromReadOnlyChange,
  onInstructionFilesChange,
  onInstructionsChange,
}: {
  projectId: string | null;
  revision: string;
  autoLoad: boolean;
  loadFromReadOnly: boolean;
  instructionFiles: string[];
  instructions: string;
  onAutoLoadChange: (v: boolean) => void;
  onLoadFromReadOnlyChange: (v: boolean) => void;
  onInstructionFilesChange: (files: string[]) => void;
  onInstructionsChange: (v: string) => void;
}) {
  const { t, fmt } = useI18n();
  const [report, setReport] = useState<DiscoveryReport | null>(null);
  const [newFile, setNewFile] = useState("");

  useEffect(() => {
    if (!projectId) {
      setReport(null);
      return;
    }
    let cancelled = false;
    void projects
      .previewInstructions(projectId)
      .then((res) => {
        if (!cancelled) setReport(res);
      })
      .catch(() => {
        if (!cancelled) setReport(null);
      });
    return () => {
      cancelled = true;
    };
  }, [projectId, revision]);

  const addFile = () => {
    const clean = newFile.trim();
    if (!clean || clean.includes("/") || clean.includes("\\") || clean === "." || clean === "..") return;
    if (!instructionFiles.includes(clean)) {
      onInstructionFilesChange([...instructionFiles, clean]);
    }
    setNewFile("");
  };

  const removeFile = (name: string) => {
    onInstructionFilesChange(instructionFiles.filter((f) => f !== name));
  };

  const renderFileRow = (f: DiscoveredInstructionFile, idx: number) => {
    const active = f.status === "frozen" || f.status === "included";
    const sizeText = active
      ? `${formatKib(f.included_bytes)} · ~${fmt.number(f.estimated_tokens)} tok`
      : formatKib(f.original_bytes);
    return (
      <div key={`${f.root_alias ?? "global"}:${f.file_name}:${idx}`} className="proj-inst-row">
        <div className="proj-inst-row-left">
          <span className={`proj-root-alias-chip ${f.is_global ? "is-global" : ""}`}>
            {f.is_global ? t("projects.globalScope") : (f.root_alias ?? "")}
          </span>
          <span className="proj-inst-path" title={f.display_path}>
            {f.display_path}
          </span>
          {f.is_primary && <span className="proj-badge primary">{t("projects.rootPrimary")}</span>}
        </div>
        <div className="proj-inst-row-right">
          <span className="proj-inst-size">{sizeText}</span>
          {f.truncated && <span className="proj-badge warn">{t("projects.statusTruncated")}</span>}
          <span className={`proj-badge ${statusTone(f.status)}`}>{t(STATUS_LABEL[f.status])}</span>
        </div>
      </div>
    );
  };

  return (
    <section className="proj-card">
      <div className="proj-card-head">
        <div>
          <h2>{t("projects.discoveryTitle")}</h2>
          <p className="muted proj-card-sub">{t("projects.discoveryDesc")}</p>
        </div>
      </div>

      <div className="proj-inst-toggles">
        <Checkbox checked={autoLoad} onChange={onAutoLoadChange} label={t("projects.autoLoad")} />
        <Checkbox
          checked={loadFromReadOnly}
          onChange={onLoadFromReadOnlyChange}
          label={t("projects.loadFromReadOnly")}
        />
      </div>

      <div className="proj-inst-order">
        <div className="proj-inst-label">{t("projects.discoveryOrder")}</div>
        <div className="proj-inst-chips">
          {instructionFiles.map((name) => (
            <span key={name} className="proj-inst-chip">
              <span>{name}</span>
              <button
                type="button"
                className="proj-inst-chip-rm"
                aria-label={`${t("common.delete")} ${name}`}
                onClick={() => removeFile(name)}
              >
                <XIcon size={11} />
              </button>
            </span>
          ))}
          <div className="proj-inst-add">
            <input
              type="text"
              value={newFile}
              placeholder={t("projects.discoveryOrderPlaceholder")}
              onChange={(e) => setNewFile(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  addFile();
                }
              }}
            />
            <button type="button" className="btn ghost small" onClick={addFile} disabled={!newFile.trim()}>
              <PlusIcon size={12} />
            </button>
          </div>
        </div>
      </div>

      {projectId && report && (
        <div className="proj-inst-preview">
          <div className="proj-inst-preview-head">
            <span className="proj-inst-label">{t("projects.detectedFiles")}</span>
            <span className="proj-inst-budget">
              {t("projects.detectedBudget", {
                used: formatKib(report.total_bytes),
                max: formatKib(report.max_total_bytes),
                perRoot: formatKib(report.max_bytes_per_root),
              })}
            </span>
          </div>
          {report.files.length === 0 ? (
            <div className="muted proj-inst-empty">{t("projects.detectedEmpty")}</div>
          ) : (
            <div className="proj-inst-list">{report.files.map(renderFileRow)}</div>
          )}
        </div>
      )}

      <div className="proj-inst-override">
        <div className="proj-inst-preview-head">
          <span className="proj-inst-label">{t("projects.overrideTitle")}</span>
          <span className="muted proj-inst-prec">{t("projects.overridePrecedence")}</span>
        </div>
        <textarea
          rows={4}
          aria-label={t("projects.overrideTitle")}
          value={instructions}
          placeholder={t("projects.instructionsPlaceholder")}
          onChange={(e) => onInstructionsChange(e.target.value)}
        />
      </div>
    </section>
  );
}
