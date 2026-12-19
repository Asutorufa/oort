import { motion, useReducedMotion } from "motion/react";
import type { ToolCall, ToolResult } from "../../../api/types";
import { MemoryIcon } from "../../../brand/Icons";
import { navigate } from "../../../hooks/useHashRoute";
import { useT } from "../../../i18n";
import { isMemorySave, parseRemembered } from "../../../lib/memories";
import { enter } from "../../../lib/motion";
import "../../../styles/memories.css";

/**
 * After a `memory_save` (#257): a quiet, non-blocking chip ("Remembered: Prefers window seats ·
 * Edit") that opens the entry in the Memory Notebook.
 */
export function RememberedChips({ calls, results }: { calls: ToolCall[]; results: Map<string, ToolResult> }) {
  const t = useT();
  const reduced = useReducedMotion() ?? false;
  return calls.flatMap((call) => {
    const result = results.get(call.id);
    if (!isMemorySave(call.name) || !result || result.is_error) return [];
    const saved = parseRemembered(result.content);
    if (!saved) return [];
    const label = t(saved.status === "updated" ? "memnb.rememberedUpdated" : "memnb.remembered", { title: saved.title });
    return [
      <motion.div key={`${call.id}:memory`} className="mem-remembered" role="status" variants={enter} initial={reduced ? false : "hidden"} animate="shown">
        <MemoryIcon size={13} />
        <span className="mem-remembered-text" title={label}>
          {label}
        </span>
        <span aria-hidden="true">·</span>
        <button type="button" className="mem-remembered-edit" onClick={() => navigate("memories", saved.id)}>
          {t("memnb.edit")}
        </button>
      </motion.div>,
    ];
  });
}
