// Which tuning options a vendor understands, and where those living in `extra_body` go.
import type { PromptCacheTtl, ProviderDefaults, ProviderKind, ServiceTier, Vendor } from "../../api/types";

export type VendorFamily = "anthropic" | "openai" | "gemini" | "other";

export function vendorFamily(vendor: Vendor, kind: ProviderKind): VendorFamily {
  if (kind === "mock") return "other";
  if (vendor === "anthropic" || kind === "anthropic") return "anthropic";
  if (vendor === "openai") return "openai";
  if (kind === "gemini") return "gemini";
  return "other";
}

/** Prompt cache lifetimes each family takes (besides its default). */
export const CACHE_TTLS: Record<VendorFamily, PromptCacheTtl[]> = {
  anthropic: ["5m", "1h"],
  openai: ["24h"],
  gemini: [],
  other: [],
};

export const SERVICE_TIERS: ServiceTier[] = ["auto", "default", "flex", "priority"];

/** OpenAI Responses `text.verbosity`. */
export const VERBOSITY_PATH = ["text", "verbosity"] as const;
export const VERBOSITY = ["low", "medium", "high"] as const;

/** Gemini `generationConfig.mediaResolution`. */
export const MEDIA_RESOLUTION_PATH = ["generationConfig", "mediaResolution"] as const;
export const MEDIA_RESOLUTION = {
  low: "MEDIA_RESOLUTION_LOW",
  medium: "MEDIA_RESOLUTION_MEDIUM",
  high: "MEDIA_RESOLUTION_HIGH",
} as const;
export type MediaResolution = keyof typeof MEDIA_RESOLUTION;

export const mediaResolutionOf = (raw: unknown): MediaResolution | null =>
  (Object.keys(MEDIA_RESOLUTION) as MediaResolution[]).find((k) => MEDIA_RESOLUTION[k] === raw) ?? null;

/** The defaults sent for this vendor: options it does not take are dropped, not kept hidden. */
export function vendorDefaults(vendor: Vendor, kind: ProviderKind, d: ProviderDefaults): ProviderDefaults {
  const family = vendorFamily(vendor, kind);
  const out: ProviderDefaults = { ...d };
  if (out.top_p == null) delete out.top_p;
  if (!out.prompt_cache_ttl || !CACHE_TTLS[family].includes(out.prompt_cache_ttl)) delete out.prompt_cache_ttl;
  if (!out.service_tier || family !== "openai") delete out.service_tier;
  return out;
}
