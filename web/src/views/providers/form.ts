// The provider editor's form state and its mapping to and from the API.
import { DEFAULT_PROVIDER_DEFAULTS, type Provider, type ProviderDefaults, type ProviderInput, type ProviderKind, type ServerToolConfig, type Vendor } from "../../api/types";
import { VENDOR_PRESETS } from "../../api/vendorCatalog";
import { parseExtraBody } from "./extraBody";
import { vendorDefaults } from "./vendorOptions";

export interface Form {
  name: string;
  vendor: Vendor;
  kind: ProviderKind;
  base_url: string;
  api_key: string;
  default_model: string;
  extra_headers: Record<string, string>;
  default_server_tools: ServerToolConfig;
  extra_body_text: string;
  is_enabled: boolean;
  auto_retry: { enabled: boolean; max_attempts: number };
  defaults: ProviderDefaults;
}

export const KNOWN_DEFAULT_URLS = new Set(
  VENDOR_PRESETS.flatMap((v) =>
    v.protocols.flatMap((p) => [p.defaultBaseUrl, ...(p.regions?.map((r) => r.baseUrl) ?? [])]),
  ).filter(Boolean),
);

export const blank: Form = {
  name: "",
  vendor: "openai",
  kind: "openai",
  base_url: "",
  api_key: "",
  default_model: "",
  extra_headers: {},
  default_server_tools: {},
  extra_body_text: "",
  is_enabled: true,
  auto_retry: { enabled: false, max_attempts: 3 },
  defaults: DEFAULT_PROVIDER_DEFAULTS,
};

export const toForm = (p: Provider): Form => ({
  name: p.name,
  vendor: p.vendor ?? "custom",
  kind: p.kind,
  base_url: p.base_url ?? "",
  api_key: "",
  default_model: p.default_model,
  extra_headers: p.extra_headers,
  default_server_tools: p.default_server_tools ?? {},
  extra_body_text: p.extra_body ? JSON.stringify(p.extra_body, null, 2) : "",
  is_enabled: p.is_enabled,
  auto_retry: p.auto_retry ?? { enabled: false, max_attempts: 3 },
  defaults: p.defaults ?? DEFAULT_PROVIDER_DEFAULTS,
});

export const toInput = (f: Form): ProviderInput => {
  const parsedExtra = parseExtraBody(f.extra_body_text);
  return {
    name: f.name.trim(),
    vendor: f.vendor,
    kind: f.kind,
    base_url: f.base_url.trim(),
    api_key: f.api_key,
    default_model: f.default_model,
    extra_headers: f.extra_headers,
    default_server_tools: f.default_server_tools,
    extra_body: parsedExtra.value,
    is_enabled: f.is_enabled,
    auto_retry: f.auto_retry,
    defaults: vendorDefaults(f.vendor, f.kind, f.defaults),
  };
};

export const OUTPUT_PRESETS = [4096, 8192, 16384, 32768, 65536];
const CONTEXT_PRESETS = [32_000, 128_000, 200_000, 1_000_000];
/** What new sessions get unless the model takes less: a longer context costs more. */
export const DEFAULT_CONTEXT = 200_000;
/** Those a model with a window of `max` takes, and all of it. */
export const contextPresets = (max: number | null) => (max ? [...CONTEXT_PRESETS.filter((n) => n < max), max] : CONTEXT_PRESETS);
export const fmtTokens = (n: number) =>
  n >= 1_000_000 && n % 1_000_000 === 0 ? `${n / 1_000_000}M` : n % 1024 === 0 ? `${n / 1024}k` : n % 1000 === 0 ? `${n / 1000}k` : String(n);
