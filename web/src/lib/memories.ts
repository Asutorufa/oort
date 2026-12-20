/** Memory Notebook (#257) helpers. Pure, so `node --test` can run them. */

export const MEMORY_CATEGORIES = ["preferences", "routines", "people", "places", "work", "general"] as const;
export type Category = (typeof MEMORY_CATEGORIES)[number];
export type ScopeType = "global" | "bot_only" | "selected_bots";

/** Who may read a memory, as the notebook's picker edits it. */
export interface Visibility {
  scope_type: ScopeType;
  allowed_bot_ids: string[];
}

/**
 * The visibility a picked set of bots means: none is everyone (`global`), one is that bot's
 * private notebook (`bot_only`), more is `selected_bots`. Unknown bot ids are dropped.
 */
export function visibilityFor(everyone: boolean, picked: readonly string[], bots: readonly string[]): Visibility {
  const ids = [...new Set(picked)].filter((id) => bots.includes(id));
  if (everyone || ids.length === 0) return { scope_type: "global", allowed_bot_ids: [] };
  return { scope_type: ids.length === 1 ? "bot_only" : "selected_bots", allowed_bot_ids: ids };
}

/** What a successful `memory_save` call returned, for the chat's "Remembered" chip. */
export interface Remembered {
  status: "saved" | "updated";
  id: string;
  title: string;
}

/** Tool names a `memory_save` call may have in the transcript (native, or through the bridge). */
export const isMemorySave = (name: string) => name === "memory_save" || name.endsWith("__memory_save");

export function parseRemembered(content: string): Remembered | null {
  try {
    const v = JSON.parse(content) as Partial<Remembered>;
    if ((v.status === "saved" || v.status === "updated") && typeof v.id === "string" && v.id && typeof v.title === "string") {
      return { status: v.status, id: v.id, title: v.title };
    }
  } catch {
    // Not JSON: a result from before #257 ("Saved memory …"), or an error.
  }
  return null;
}
