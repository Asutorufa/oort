import type { WorktreeBinding } from "../../api/types";
import { BranchIcon } from "../../brand/Icons";
import { useT } from "../../i18n";

/** `worktree: oort/fix-auth-a1b2` in the chat header (#106); opens the Git changes drawer. */
export function WorktreeHeaderPill({
  worktree,
  compact = false,
  onClick,
}: {
  worktree: WorktreeBinding | null | undefined;
  compact?: boolean;
  onClick?: () => void;
}) {
  const t = useT();
  if (!worktree) return null;
  const label = compact ? worktree.branch : t("wt.composerPill", { branch: worktree.branch });
  return (
    <button
      type="button"
      className="wt-head-pill mono"
      onClick={onClick}
      title={t("wt.pillTitle", { path: worktree.path, base: worktree.base_ref })}
    >
      <BranchIcon size={12} />
      <span>{label}</span>
    </button>
  );
}
