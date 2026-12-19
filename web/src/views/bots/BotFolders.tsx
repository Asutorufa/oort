import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import type { WorkspaceRootSpec } from "../../api/types";
import { PlusIcon, StarIcon, TrashIcon } from "../../brand/Icons";
import { Switch } from "../../components/ui";
import { WorkspacePathPicker } from "../../components/workspace/WorkspacePathPicker";
import { useT } from "../../i18n";
import { withPrimary } from "../../lib/bots";
import { collapse, instantCollapse, tap } from "../../lib/motion";

/**
 * The folders a bot with file access works in (shown while the switch is on): one is the
 * default (primary) folder where commands run, any can be read-only.
 */
export function BotFolders({ open, folders, onChange }: { open: boolean; folders: WorkspaceRootSpec[]; onChange: (f: WorkspaceRootSpec[]) => void }) {
  const t = useT();
  const reduced = useReducedMotion() ?? false;
  const set = (i: number, patch: Partial<WorkspaceRootSpec>) => onChange(folders.map((f, j) => (j === i ? { ...f, ...patch } : f)));
  const makePrimary = (i: number) => onChange(folders.map((f, j) => ({ ...f, is_primary: j === i })));
  const remove = (i: number) => onChange(withPrimary(folders.filter((_, j) => j !== i)));
  const add = () => onChange(withPrimary([...folders, { path: "", is_primary: folders.length === 0, read_only: false }]));

  return (
    <AnimatePresence initial={false}>
      {open && (
        <motion.div className="bot-folders" variants={reduced ? instantCollapse : collapse} initial="closed" animate="open" exit="closed">
          <div className="bot-folders-inner">
            <span className="bot-folders-title">{t("bots.folders")}</span>
            <p className="muted">{t("bots.foldersHint")}</p>
            {folders.map((f, i) => (
              <div key={i} className={`bot-folder ${f.is_primary ? "primary" : ""}`}>
                <WorkspacePathPicker value={f.path} onChange={(path) => set(i, { path })} ariaLabel={t("bots.folderPath", { n: i + 1 })} placeholder={t("bots.folderPlaceholder")} />
                <div className="bot-folder-actions">
                  <button
                    type="button"
                    className={`bot-folder-primary ${f.is_primary ? "on" : ""}`}
                    role="radio"
                    aria-checked={f.is_primary}
                    onClick={() => makePrimary(i)}
                    title={t("bots.folderPrimaryHint")}
                  >
                    <StarIcon size={12} filled={f.is_primary} />
                    {t("bots.folderPrimary")}
                  </button>
                  <Switch size="sm" label={t("bots.folderReadOnly")} checked={f.read_only} onChange={(read_only) => set(i, { read_only })} />
                  <motion.button type="button" className="btn ghost icon" whileTap={reduced ? undefined : tap} onClick={() => remove(i)} aria-label={t("bots.folderRemove")} title={t("bots.folderRemove")}>
                    <TrashIcon size={13} />
                  </motion.button>
                </div>
              </div>
            ))}
            <button type="button" className="ev-link bot-folder-add" onClick={add}>
              <PlusIcon size={12} />
              {t("bots.folderAdd")}
            </button>
          </div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
