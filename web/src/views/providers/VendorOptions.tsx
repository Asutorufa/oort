// Sampling and vendor-specific request options: Top P for every vendor, then prompt cache
// lifetime, service tier, verbosity (OpenAI) and media resolution (Gemini).
import { useId } from "react";
import type { PromptCacheTtl, ProviderDefaults, ProviderKind, ServiceTier, Vendor } from "../../api/types";
import { useI18n } from "../../i18n";
import { Collapse, SegmentedControl } from "../../components/ui";
import { getPath, type JsonObject } from "./extraBody";
import { Label, SliderField } from "./parts";
import {
  CACHE_TTLS,
  MEDIA_RESOLUTION,
  MEDIA_RESOLUTION_PATH,
  mediaResolutionOf,
  SERVICE_TIERS,
  VERBOSITY,
  VERBOSITY_PATH,
  vendorFamily,
  type MediaResolution,
} from "./vendorOptions";

type Unset = "";

export function VendorOptions({
  vendor,
  kind,
  defaults,
  setDefault,
  extraBody,
  extraBodyBroken,
  setExtra,
}: {
  vendor: Vendor;
  kind: ProviderKind;
  defaults: ProviderDefaults;
  setDefault: <K extends keyof ProviderDefaults>(k: K, v: ProviderDefaults[K]) => void;
  /** The parsed `extra_body` (null when empty or broken). */
  extraBody: JsonObject | null;
  extraBodyBroken: boolean;
  /** Sets (or with `undefined` removes) one value inside `extra_body`. */
  setExtra: (path: readonly string[], value: unknown) => void;
}) {
  const { t } = useI18n();
  const topPId = useId();
  const family = vendorFamily(vendor, kind);
  const ttls = CACHE_TTLS[family];
  const ttl = defaults.prompt_cache_ttl && ttls.includes(defaults.prompt_cache_ttl) ? defaults.prompt_cache_ttl : "";
  const verbosity = getPath(extraBody, VERBOSITY_PATH);
  const media = mediaResolutionOf(getPath(extraBody, MEDIA_RESOLUTION_PATH));
  const deflt = { value: "" as Unset, label: t("prov.default") };
  const brokenHint = extraBodyBroken ? <span className="field-hint error-text">{t("provx.extraBodyBroken")}</span> : null;

  return (
    <>
      <SliderField
        id={topPId}
        label="Top P"
        value={defaults.top_p}
        onChange={(v) => setDefault("top_p", v ?? undefined)}
        max={1}
        step={0.01}
        rest={1}
        hint={t("provx.topPHint")}
      />

      <Collapse open={ttls.length > 0}>
        <div className="pf-field pf-vendor-field">
          <Label>{t("provx.cacheTtl")}</Label>
          <SegmentedControl<PromptCacheTtl | Unset>
            full
            ariaLabel={t("provx.cacheTtl")}
            value={ttl}
            onChange={(v) => setDefault("prompt_cache_ttl", v || undefined)}
            options={[deflt, ...ttls.map((v) => ({ value: v, label: t(`provx.ttl.${v}`) }))]}
          />
          <span className="field-hint">{family === "anthropic" ? t("provx.cacheTtlAnthropic") : t("provx.cacheTtlOpenai")}</span>
        </div>
      </Collapse>

      <Collapse open={family === "openai"}>
        <div className="pf-grid pf-vendor-field">
          <div className="pf-field">
            <Label>{t("provx.serviceTier")}</Label>
            <SegmentedControl<ServiceTier | Unset>
              full
              ariaLabel={t("provx.serviceTier")}
              value={defaults.service_tier ?? ""}
              onChange={(v) => setDefault("service_tier", v || undefined)}
              options={[deflt, ...SERVICE_TIERS.map((v) => ({ value: v, label: t(`provx.tier.${v}`) }))]}
            />
            <span className="field-hint">{t("provx.serviceTierHint")}</span>
          </div>
          {kind === "openai" && (
            <div className="pf-field">
              <Label>{t("provx.verbosity")}</Label>
              <SegmentedControl<string>
                full
                disabled={extraBodyBroken}
                ariaLabel={t("provx.verbosity")}
                value={typeof verbosity === "string" && (VERBOSITY as readonly string[]).includes(verbosity) ? verbosity : ""}
                onChange={(v) => setExtra(VERBOSITY_PATH, v || undefined)}
                options={[deflt, ...VERBOSITY.map((v) => ({ value: v, label: t(`provx.level.${v}`) }))]}
              />
              {brokenHint ?? <span className="field-hint">{t("provx.verbosityHint")}</span>}
            </div>
          )}
        </div>
      </Collapse>

      <Collapse open={family === "gemini"}>
        <div className="pf-field pf-vendor-field">
          <Label>{t("provx.mediaResolution")}</Label>
          <SegmentedControl<MediaResolution | Unset>
            full
            disabled={extraBodyBroken}
            ariaLabel={t("provx.mediaResolution")}
            value={media ?? ""}
            onChange={(v) => setExtra(MEDIA_RESOLUTION_PATH, v ? MEDIA_RESOLUTION[v] : undefined)}
            options={[deflt, ...(Object.keys(MEDIA_RESOLUTION) as MediaResolution[]).map((v) => ({ value: v, label: t(`provx.level.${v}`) }))]}
          />
          {brokenHint ?? <span className="field-hint">{t("provx.mediaResolutionHint")}</span>}
        </div>
      </Collapse>
    </>
  );
}
