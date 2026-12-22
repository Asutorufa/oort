import { useEffect, useState } from "react";
import type { Preset, Provider, ReasoningEffort } from "../../api/types";

/**
 * The model and thinking pickers on the new-chat screen while a preset (bot) is picked; Everyday
 * shows them with Advanced. The preset keeps its provider, tools and memory; only what the user
 * changes here overrides its model or thinking for the new chat, so an untouched picker sends
 * nothing.
 */
export function useBotOverride(bot: Preset | undefined, providers: Provider[]) {
  const [model, setModel] = useState("");
  const [effort, setEffort] = useState<ReasoningEffort>("default");
  const provider = bot ? providers.find((p) => p.id === bot.provider_id) : undefined;

  useEffect(() => {
    setModel("");
    setEffort("default");
  }, [bot?.id]);

  const base = bot?.model.trim() || provider?.default_model || "";
  return {
    active: Boolean(bot && provider),
    provider,
    model: model || base,
    onModel: (m: string) => setModel(m === base ? "" : m),
    effort,
    onEffort: setEffort,
    effectiveEffort: bot && bot.reasoning_effort !== "default" ? bot.reasoning_effort : provider?.defaults?.reasoning_effort,
    /** The overrides to add to a session created with the bot. */
    request: { model: model || undefined, reasoning_effort: effort !== "default" ? effort : undefined },
  };
}
