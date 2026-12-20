// "Refresh tools & prompt": what a refresh changed, in a few words for its toast.
import type { RefreshPrefixResult } from "../api";
import type { Key } from "../i18n";

type Changes = Pick<RefreshPrefixResult, "changed" | "prompt_changed" | "added_tools" | "removed_tools" | "updated_tools" | "prompt_kept">;
type Translate = (key: Key, params?: Record<string, string | number>) => string;

export function refreshSummary(t: Translate, r: Changes): string {
  if (!r.changed) return t("refresh.none");
  const parts = [
    r.added_tools.length > 0 && t("refresh.added", { n: r.added_tools.length }),
    r.removed_tools.length > 0 && t("refresh.removed", { n: r.removed_tools.length }),
    r.updated_tools.length > 0 && t("refresh.updated", { n: r.updated_tools.length }),
    r.prompt_changed && t("refresh.prompt"),
    r.prompt_kept && t("refresh.promptKept"),
  ].filter((p): p is string => !!p);
  return t("refresh.done", { summary: parts.join(", ") });
}
