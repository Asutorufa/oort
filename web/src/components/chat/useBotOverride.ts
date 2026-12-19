import { useEffect, useState } from "react";
import type { Preset, Provider, ReasoningEffort } from "../../api/types";
import { modelList } from "../../lib/modelList";

/**
 * Everyday's Advanced model and thinking pickers on the new-chat screen while a bot is picked.
 * The bot keeps its provider, tools and memory; only what the user changes here overrides its
 * model or thinking for the new chat, so an untouched picker sends nothing.
 */
export function useBotOverride(bot: Preset | undefined, providers: Provider[]) {
  const [model, setModel] = useState("");
  const [effort, setEffort] = useState<ReasoningEffort>("default");
  const [models, setModels] = useState<string[] | "failed">([]);
  const provider = bot ? providers.find((p) => p.id === bot.provider_id) : undefined;

  useEffect(() => {
    setModel("");
    setEffort("default");
  }, [bot?.id]);

  const providerId = provider?.id;
  useEffect(() => {
    let live = true;
    setModels([]);
    if (providerId) modelList(providerId).then((m) => live && setModels(m), () => live && setModels("failed"));
    return () => {
      live = false;
    };
  }, [providerId]);

  const base = bot?.model.trim() || provider?.default_model || "";
  return {
    active: Boolean(bot && provider),
    vendor: provider?.vendor,
    model: model || base,
    models: models === "failed" ? [] : models,
    modelsFailed: models === "failed",
    onModel: (m: string) => setModel(m === base ? "" : m),
    effort,
    onEffort: setEffort,
    effectiveEffort: bot && bot.reasoning_effort !== "default" ? bot.reasoning_effort : provider?.defaults?.reasoning_effort,
    /** The overrides to add to a session created with the bot. */
    request: { model: model || undefined, reasoning_effort: effort !== "default" ? effort : undefined },
  };
}
