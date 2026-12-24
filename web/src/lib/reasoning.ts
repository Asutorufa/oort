// Which thinking levels to offer for a model, and what a saved one becomes there.
import type { ThinkingInfo } from "../api/modelCatalog";
import type { ReasoningEffort } from "../api/types";

export const REASONING_EFFORTS = ["default", "off", "minimal", "low", "medium", "high", "xhigh", "max"] as const satisfies readonly ReasoningEffort[];

/** `on`: the level of a model that only has a switch. */
export type ReasoningName = ReasoningEffort | "on";

export interface ReasoningChoices {
  options: { value: ReasoningEffort; name: ReasoningName }[];
  /** The option in effect. */
  value: ReasoningEffort;
  name: ReasoningName;
  /** The saved setting, when the model does not take it and `value` is sent instead. */
  replaced?: ReasoningEffort;
}

/** Without `info` (not loaded, or the provider is gone) every level is offered. */
export function reasoningChoices(info: ThinkingInfo | undefined, saved: ReasoningEffort): ReasoningChoices {
  const name = (v: ReasoningEffort): ReasoningName => (info?.switch && v !== "off" && v !== "default" ? "on" : v);
  const values: readonly ReasoningEffort[] = info ? ["default", ...info.options] : REASONING_EFFORTS;
  const value = saved === "default" ? saved : (info?.sent[saved] ?? saved);
  // Any level turns a switch on.
  const same = value === saved || (name(value) === "on" && saved !== "off");
  return { options: values.map((v) => ({ value: v, name: name(v) })), value, name: name(value), replaced: same ? undefined : saved };
}
