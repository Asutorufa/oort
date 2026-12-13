import { useEffect, useState } from "react";
import { providers } from "../../api";
import { acp } from "../../api/acp";
import { Combobox, Select } from "../../components/ui";
import { useResource } from "../../hooks/useResource";
import { useT } from "../../i18n";
import { modelList } from "../../lib/modelList";
import { AuField } from "./kit";

export interface ModelChoice {
  provider_id: string | null;
  model: string | null;
}

/** The provider and model of `from`, as both are sent: no provider, no model. */
export const modelChoice = (from?: { provider_id?: string | null; model?: string | null }): ModelChoice => ({
  provider_id: from?.provider_id ?? null,
  model: from?.model ?? null,
});

/** The model that unattended sessions use instead of the preset's or the project's. */
export function ModelFields({
  value,
  onChange,
  external,
  driver,
  onDriver,
}: {
  value: ModelChoice;
  onChange: (v: ModelChoice) => void;
  /** An external agent runs the sessions and has its own models. */
  external?: boolean;
  /** The external agent chosen (triggers): with `onDriver`, agents are offered beside providers. */
  driver?: string | null;
  onDriver?: (agent: string | null) => void;
}) {
  const t = useT();
  const all = useResource(() => providers.list());
  const agents = useResource(() => (onDriver ? acp.list() : Promise.resolve([])));
  external = external || !!driver;
  const [models, setModels] = useState<string[]>([]);
  const id = external ? null : value.provider_id;
  const provider = all.data?.find((p) => p.id === id);
  useEffect(() => {
    setModels([]);
    if (!id) return;
    let live = true;
    // Without a list the model can still be typed.
    modelList(id).then((m) => live && setModels(m), () => {});
    return () => {
      live = false;
    };
  }, [id]);
  return (
    <div className="au-grid two">
      <AuField label={t(onDriver ? "auto.providerOrAgent" : "picker.provider")}>
        <Select
          value={driver ? `agent:${driver}` : (id ?? "")}
          disabled={external && !onDriver}
          ariaLabel={t(onDriver ? "auto.providerOrAgent" : "picker.provider")}
          onChange={(v) => {
            if (v.startsWith("agent:")) {
              onDriver?.(v.slice(6));
              onChange({ provider_id: null, model: null });
            } else {
              onDriver?.(null);
              onChange({ provider_id: v || null, model: null });
            }
          }}
          options={[
            { value: "", label: t(external && !onDriver ? "auto.agentModel" : "auto.inheritModel") },
            ...(id && all.data && !provider ? [{ value: id, label: id }] : []),
            ...(all.data ?? []).filter((p) => p.is_enabled || p.id === id).map((p) => ({ value: p.id, label: p.name })),
            ...(agents.data ?? [])
              .filter((a) => a.enabled || a.id === driver)
              .map((a) => ({
                value: `agent:${a.id}`,
                label: t(a.options.protocol === "codex_app_server" ? "auto.agentCodex" : "auto.agentAcp", { name: a.name }),
              })),
            // An agent that is gone stays visible until another choice is made.
            ...(driver && agents.data && !agents.data.some((a) => a.id === driver) ? [{ value: `agent:${driver}`, label: driver }] : []),
          ]}
        />
      </AuField>
      <AuField label={t("picker.model")}>
        <div className="au-box">
          <Combobox
            className="mono"
            ariaLabel={t("picker.model")}
            disabled={!id}
            value={(id && value.model) || ""}
            onChange={(model) => onChange({ provider_id: id, model: model.trim() || null })}
            options={models}
            placeholder={external ? t("auto.agentModel") : provider?.default_model || "—"}
          />
        </div>
      </AuField>
    </div>
  );
}
