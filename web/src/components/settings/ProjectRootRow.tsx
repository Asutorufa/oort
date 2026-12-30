import { ServerIcon, XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";

/**
 * One folder of a project: its name, what may be done there and how to change that; under it the
 * whole path, which is what tells two roots apart.
 */
export function ProjectRootRow({ root, path, location, instructions, first, last, onMove, onPrimary, onReadOnly, onInstructions, onRemove }: {
  root: { alias: string; is_primary?: boolean; read_only?: boolean };
  path: string;
  location?: { label: string; hint?: string; remote?: boolean };
  /** Whether its AGENTS.md is read; not known of a remote root, or before the project is saved. */
  instructions?: boolean;
  first?: boolean;
  last?: boolean;
  onMove?: (by: -1 | 1) => void;
  onPrimary: () => void;
  onReadOnly: () => void;
  onInstructions?: () => void;
  onRemove: () => void;
}) {
  const t = useT();
  return (
    <div className="proj-root-row">
      <div className="proj-root-head">
        <span className="proj-root-alias">{root.alias}</span>
        {root.is_primary && <span className="proj-root-meta">{t("projects.rootPrimaryCwd")}</span>}
        {location && (
          <span className="proj-root-meta" title={location.hint}>
            {location.remote && <ServerIcon size={11} />}
            {location.label}
          </span>
        )}
      </div>
      <div className="proj-root-actions">
        {!root.is_primary && (
          <button type="button" className="proj-root-link-btn" onClick={onPrimary}>
            {t("projects.setPrimary")}
          </button>
        )}
        <button type="button" className="proj-root-link-btn" onClick={onReadOnly}>
          {t(root.read_only ? "projects.rootReadOnly" : "projects.rootReadWrite")}
        </button>
        {instructions !== undefined && (
          <button type="button" className="proj-root-link-btn" onClick={onInstructions}>
            {t(instructions ? "projects.rootInstructionsOn" : "projects.rootInstructionsOff")}
          </button>
        )}
        {onMove && (
          <span className="proj-root-reorder">
            <button type="button" disabled={first} aria-label={t("projects.moveUp")} title={t("projects.moveUp")} onClick={() => onMove(-1)}>
              ▲
            </button>
            <button type="button" disabled={last} aria-label={t("projects.moveDown")} title={t("projects.moveDown")} onClick={() => onMove(1)}>
              ▼
            </button>
          </span>
        )}
        <button type="button" className="proj-root-link-btn is-remove" aria-label={t("projects.removeRoot")} title={t("projects.removeRoot")} onClick={onRemove}>
          <XIcon size={13} />
        </button>
      </div>
      <div className="proj-root-path">{path}</div>
    </div>
  );
}
