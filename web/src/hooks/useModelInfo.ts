import { useEffect, useState } from "react";
import { modelCatalog, type ModelInfo } from "../api/modelCatalog";
import type { ProviderInput, ReasoningEffort } from "../api/types";
import { useT } from "../i18n";
import { reasoningChoices } from "../lib/reasoning";

const cache = new Map<string, Promise<ModelInfo>>();
/** The answers in `cache` that have arrived, to be had while rendering. */
const resolved = new Map<string, ModelInfo>();
const watchers = new Set<() => void>();

/** Asks again, after a setting was refused or a provider may have changed. */
export function forgetModelInfo() {
  cache.clear();
  resolved.clear();
  watchers.forEach((w) => w());
}

function ask(key: string, load: () => Promise<ModelInfo>): Promise<ModelInfo> {
  const known = cache.get(key);
  if (known) return known;
  const answer = load();
  cache.set(key, answer);
  // An answer that was forgotten while on its way is not kept.
  const current = () => cache.get(key) === answer;
  answer.then(
    (info) => current() && resolved.set(key, info),
    () => current() && cache.delete(key),
  );
  return answer;
}

/**
 * What `model` of a provider takes; undefined until known. While another model is asked about, the
 * last answer stays, so what is drawn from it does not jump twice. `input`: the form of a provider
 * that is being edited (`providerId` null: a new one), asked about once typing pauses.
 */
export function useModelInfo(providerId: string | null | undefined, model: string, input?: ProviderInput): ModelInfo | undefined {
  // Only what the answer depends on: not a key, and not every keystroke elsewhere in the form.
  const form = input && JSON.stringify({ kind: input.kind, vendor: input.vendor, base_url: input.base_url });
  const key = model && (providerId || form) ? JSON.stringify([providerId ?? null, model, form]) : null;
  const [known, setKnown] = useState<ModelInfo>();
  const [round, setRound] = useState(0);

  useEffect(() => {
    const again = () => setRound((n) => n + 1);
    watchers.add(again);
    return () => {
      watchers.delete(again);
    };
  }, []);

  useEffect(() => {
    if (!key) {
      setKnown(undefined);
      return;
    }
    let live = true;
    const load = () => {
      ask(key, () => modelCatalog.modelInfo(providerId ?? null, model, form ? (JSON.parse(form) as ProviderInput) : undefined)).then(
        (info) => live && setKnown(info),
        () => live && setKnown(undefined),
      );
    };
    const timer = form && !cache.has(key) ? setTimeout(load, 300) : void load();
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [key, round]); // eslint-disable-line react-hooks/exhaustive-deps

  return key ? (resolved.get(key) ?? known) : undefined;
}

/** The thinking levels of a model with their texts, and what the saved one comes to. */
export function useReasoning(info: ModelInfo | undefined, saved: ReasoningEffort) {
  const t = useT();
  const { options, value, name, replaced } = reasoningChoices(info?.thinking, saved);
  return {
    value,
    label: t(`reasoning.${name}`),
    description: t(`reasoning.${name}.desc`),
    options: options.map((o) => ({ value: o.value, label: t(`reasoning.${o.name}`), title: t(`reasoning.${o.name}.desc`) })),
    /** Nothing to choose: the model does not think, or always does. */
    fixed: options.length < 2,
    /** Said when the saved level is not the one sent. */
    note: replaced && t(value === "default" ? "reasoning.notTaken" : "reasoning.replaced", { asked: t(`reasoning.${replaced}`), sent: t(`reasoning.${name}`) }),
  };
}
