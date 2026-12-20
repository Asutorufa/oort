// OpenRouter "Routing & policy": the `provider` and `models` objects of `extra_body`, as
// controls. Provider slugs are suggested from OpenRouter's own listings when they load, and
// typed freely when they do not.
import { AnimatePresence, motion } from "motion/react";
import { useEffect, useState } from "react";
import { errorText, providers as providersApi } from "../../api";
import type { ProviderKind } from "../../api/types";
import { Spinner } from "../../brand/Icons";
import { useI18n } from "../../i18n";
import { SegmentedControl, Switch } from "../../components/ui";
import { ChipInput } from "./ChipInput";
import type { JsonObject } from "./extraBody";
import {
  QUANTIZATIONS,
  readRouting,
  ROUTE_SORTS,
  suggestions,
  writeRouting,
  type DataCollection,
  type ModelEndpoint,
  type RouteProvider,
  type RouteSort,
  type Routing,
  type Suggestion,
} from "./openrouter";
import { Label, Section } from "./parts";

type Candidates =
  | { status: "loading" }
  | { status: "ready"; providers: RouteProvider[]; endpoints: ModelEndpoint[] }
  | { status: "offline"; error: string };

/** OpenRouter's providers (and the chosen model's), refetched as the URL or model changes. */
function useCandidates(providerId: string | null, kind: ProviderKind, baseUrl: string, model: string): Candidates {
  const [state, setState] = useState<Candidates>({ status: "loading" });
  useEffect(() => {
    let live = true;
    setState((s) => (s.status === "ready" ? s : { status: "loading" }));
    const timer = window.setTimeout(() => {
      const input = providerId
        ? { base_url: baseUrl.trim() }
        : { kind, vendor: "openrouter" as const, base_url: baseUrl.trim(), default_model: model.trim() };
      providersApi
        .openrouterProviders(providerId, input, model.trim() || undefined)
        .then((r) => live && setState({ status: "ready", providers: r.providers, endpoints: r.endpoints }))
        .catch((e) => live && setState({ status: "offline", error: errorText(e) }));
    }, 400);
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [providerId, kind, baseUrl, model]);
  return state;
}

/** A price in USD per million tokens; typed as text so "0." survives while typing. */
function PriceField({ id, value, onChange }: { id: string; value: number | null; onChange: (v: number | null) => void }) {
  const { t } = useI18n();
  const [text, setText] = useState(value == null ? "" : String(value));
  useEffect(() => {
    const typed = text.trim() === "" ? null : Number(text);
    if (typed !== value) setText(value == null ? "" : String(value));
  }, [value]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <div className="input-affix">
      <input
        id={id}
        inputMode="decimal"
        className="tabular"
        placeholder={t("provx.noLimit")}
        value={text}
        onChange={(e) => {
          const raw = e.target.value.replace(/[^\d.]/g, "").replace(/(\..*)\./g, "$1");
          setText(raw);
          const n = raw === "" || raw === "." ? null : Number(raw);
          onChange(n != null && Number.isFinite(n) ? n : null);
        }}
      />
      <span className="affix-text">{t("provx.perMillion")}</span>
    </div>
  );
}

export function OpenRouterOptions({
  providerId,
  kind,
  baseUrl,
  model,
  models,
  extraBody,
  extraBodyBroken,
  editExtra,
}: {
  providerId: string | null;
  kind: ProviderKind;
  baseUrl: string;
  model: string;
  /** Model ids already fetched for this provider (suggested as fallbacks). */
  models: string[];
  extraBody: JsonObject | null;
  extraBodyBroken: boolean;
  editExtra: (change: (body: JsonObject | null) => JsonObject | null) => void;
}) {
  const { t } = useI18n();
  const r = readRouting(extraBody);
  const update = (patch: Partial<Routing>) => editExtra((body) => writeRouting(body, { ...readRouting(body), ...patch }));
  const cands = useCandidates(providerId, kind, baseUrl, model);
  const ready = cands.status === "ready" ? cands : null;
  const suggestFor = (taken: string[]) =>
    ready ? (q: string) => suggestions(ready.providers, ready.endpoints, q, taken) : undefined;
  const serving = ready?.endpoints.length ?? 0;
  const modelSuggest = (q: string): Suggestion[] => {
    const needle = q.trim().toLowerCase();
    return models
      .filter((m) => m !== model && !r.models.includes(m) && (!needle || m.toLowerCase().includes(needle)))
      .map((m) => ({ value: m, label: m, serves: false }));
  };
  const slugPlaceholder = ready ? t("provx.pickProviders") : t("provx.typeProviders");
  const sortOptions: { value: RouteSort | ""; label: string }[] = [
    { value: "", label: t("prov.default") },
    ...ROUTE_SORTS.map((s) => ({ value: s, label: t(`provx.sort.${s}`) })),
  ];

  return (
    <Section
      title={t("provx.routing")}
      description={t("provx.routingSub")}
      aside={
        <AnimatePresence mode="wait" initial={false}>
          <motion.span
            key={cands.status}
            className={`pf-routing-status ${cands.status}`}
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            transition={{ duration: 0.12 }}
            title={cands.status === "offline" ? cands.error : undefined}
          >
            {cands.status === "loading" ? (
              <>
                <Spinner size={12} /> {t("provx.loadingProviders")}
              </>
            ) : cands.status === "ready" ? (
              serving ? t("provx.providersServing", { count: ready!.providers.length, serving }) : t("provx.providersFound", { count: ready!.providers.length })
            ) : (
              t("provx.providersOffline")
            )}
          </motion.span>
        </AnimatePresence>
      }
    >
      {extraBodyBroken && <div className="pf-routing-broken">{t("provx.extraBodyBroken")}</div>}
      <fieldset className="pf-fieldset" disabled={extraBodyBroken}>
        <div className="pf-field">
          <Label>{t("provx.sortLabel")}</Label>
          <SegmentedControl<RouteSort | "">
            full
            disabled={extraBodyBroken}
            ariaLabel={t("provx.sortLabel")}
            value={r.sort ?? ""}
            onChange={(v) => update({ sort: v || null })}
            options={sortOptions}
          />
          <span className="field-hint">{t("provx.sortHint")}</span>
        </div>

        <div className="pf-field">
          <Label>{t("provx.order")}</Label>
          <ChipInput values={r.order} onChange={(order) => update({ order })} suggest={suggestFor(r.order)} placeholder={slugPlaceholder} ariaLabel={t("provx.order")} disabled={extraBodyBroken} />
          <span className="field-hint">{t("provx.orderHint")}</span>
        </div>
        <div className="pf-grid">
          <div className="pf-field">
            <Label>{t("provx.only")}</Label>
            <ChipInput values={r.only} onChange={(only) => update({ only })} suggest={suggestFor([...r.only, ...r.ignore])} placeholder={t("provx.anyProvider")} ariaLabel={t("provx.only")} disabled={extraBodyBroken} />
          </div>
          <div className="pf-field">
            <Label>{t("provx.ignore")}</Label>
            <ChipInput values={r.ignore} onChange={(ignore) => update({ ignore })} suggest={suggestFor([...r.only, ...r.ignore])} placeholder={t("provx.none")} ariaLabel={t("provx.ignore")} disabled={extraBodyBroken} />
          </div>
        </div>

        <div className="pf-switches">
          <Switch checked={r.allowFallbacks} onChange={(allowFallbacks) => update({ allowFallbacks })} label={t("provx.allowFallbacks")} description={t("provx.allowFallbacksHint")} disabled={extraBodyBroken} />
          <Switch checked={r.zdr} onChange={(zdr) => update({ zdr })} label={t("provx.zdr")} description={t("provx.zdrHint")} disabled={extraBodyBroken} />
          <Switch checked={r.requireParameters} onChange={(requireParameters) => update({ requireParameters })} label={t("provx.requireParameters")} description={t("provx.requireParametersHint")} disabled={extraBodyBroken} />
        </div>

        <div className="pf-field">
          <Label>{t("provx.dataCollection")}</Label>
          <SegmentedControl<DataCollection | "">
            full
            disabled={extraBodyBroken}
            ariaLabel={t("provx.dataCollection")}
            value={r.dataCollection ?? ""}
            onChange={(v) => update({ dataCollection: v || null })}
            options={[
              { value: "", label: t("prov.default") },
              { value: "allow", label: t("provx.allow") },
              { value: "deny", label: t("provx.deny") },
            ]}
          />
          <span className="field-hint">{t("provx.dataCollectionHint")}</span>
        </div>

        <div className="pf-field">
          <Label>{t("provx.quantizations")}</Label>
          <div className="preset-chips">
            {QUANTIZATIONS.map((q) => {
              const on = r.quantizations.includes(q);
              return (
                <button
                  key={q}
                  type="button"
                  className={`mini-chip mono ${on ? "on" : ""}`}
                  aria-pressed={on}
                  onClick={() => update({ quantizations: on ? r.quantizations.filter((x) => x !== q) : [...r.quantizations, q] })}
                >
                  {q}
                </button>
              );
            })}
          </div>
          <span className="field-hint">{t("provx.quantizationsHint")}</span>
        </div>

        <div className="pf-grid">
          <div className="pf-field">
            <Label htmlFor="pf-max-prompt">{t("provx.maxPrompt")}</Label>
            <PriceField id="pf-max-prompt" value={r.maxPrompt} onChange={(maxPrompt) => update({ maxPrompt })} />
          </div>
          <div className="pf-field">
            <Label htmlFor="pf-max-completion">{t("provx.maxCompletion")}</Label>
            <PriceField id="pf-max-completion" value={r.maxCompletion} onChange={(maxCompletion) => update({ maxCompletion })} />
          </div>
        </div>

        <div className="pf-field">
          <Label>{t("provx.fallbackModels")}</Label>
          <ChipInput values={r.models} onChange={(models) => update({ models })} suggest={models.length ? modelSuggest : undefined} placeholder="anthropic/claude-x, openai/gpt-x" ariaLabel={t("provx.fallbackModels")} disabled={extraBodyBroken} />
          <span className="field-hint">{t("provx.fallbackModelsHint")}</span>
        </div>
      </fieldset>
    </Section>
  );
}
