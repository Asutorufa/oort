// OpenRouter provider routing (`provider` and `models` in the request body), read from and
// written back to the provider's `extra_body`. Unknown keys, inside `provider` too, are kept.
import type { JsonObject } from "./extraBody";

export type RouteSort = "price" | "throughput" | "latency";
export type DataCollection = "allow" | "deny";

export const ROUTE_SORTS: RouteSort[] = ["price", "throughput", "latency"];
export const QUANTIZATIONS = ["int4", "int8", "fp4", "fp6", "fp8", "fp16", "bf16", "fp32"] as const;

export interface Routing {
  sort: RouteSort | null;
  order: string[];
  only: string[];
  ignore: string[];
  /** OpenRouter's default is to fall back; only `false` is written. */
  allowFallbacks: boolean;
  dataCollection: DataCollection | null;
  zdr: boolean;
  requireParameters: boolean;
  quantizations: string[];
  maxPrompt: number | null;
  maxCompletion: number | null;
  /** Fallback models tried after the main one. */
  models: string[];
}

export const EMPTY_ROUTING: Routing = {
  sort: null,
  order: [],
  only: [],
  ignore: [],
  allowFallbacks: true,
  dataCollection: null,
  zdr: false,
  requireParameters: false,
  quantizations: [],
  maxPrompt: null,
  maxCompletion: null,
  models: [],
};

const strings = (v: unknown): string[] =>
  Array.isArray(v) ? v.filter((s): s is string => typeof s === "string" && s.trim() !== "").map((s) => s.trim()) : [];
const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) && v >= 0 ? v : null);
const pick = <T extends string>(v: unknown, allowed: readonly T[]): T | null =>
  typeof v === "string" && (allowed as readonly string[]).includes(v) ? (v as T) : null;

const asObject = (v: unknown): JsonObject => (v && typeof v === "object" && !Array.isArray(v) ? (v as JsonObject) : {});

export function readRouting(body: JsonObject | null): Routing {
  const provider = asObject(body?.provider);
  const p = (k: string) => provider[k];
  const price = asObject(provider.max_price);
  return {
    sort: pick(p("sort"), ROUTE_SORTS),
    order: strings(p("order")),
    only: strings(p("only")),
    ignore: strings(p("ignore")),
    allowFallbacks: p("allow_fallbacks") !== false,
    dataCollection: pick(p("data_collection"), ["allow", "deny"] as const),
    zdr: p("zdr") === true,
    requireParameters: p("require_parameters") === true,
    quantizations: strings(p("quantizations")),
    maxPrompt: num(price.prompt),
    maxCompletion: num(price.completion),
    models: strings(body?.models),
  };
}

/** The body with `r` in it. Fields at their default are removed, and so is an empty `provider`. */
export function writeRouting(body: JsonObject | null, r: Routing): JsonObject | null {
  const out: JsonObject = { ...body };
  const provider: JsonObject = { ...asObject(out.provider) };
  const put = (k: string, v: unknown) => {
    if (v === undefined) delete provider[k];
    else provider[k] = v;
  };
  const list = (v: string[]) => {
    const clean = [...new Set(v.map((s) => s.trim()).filter(Boolean))];
    return clean.length ? clean : undefined;
  };
  put("sort", r.sort ?? undefined);
  put("order", list(r.order));
  put("only", list(r.only));
  put("ignore", list(r.ignore));
  put("allow_fallbacks", r.allowFallbacks ? undefined : false);
  put("data_collection", r.dataCollection ?? undefined);
  put("zdr", r.zdr ? true : undefined);
  put("require_parameters", r.requireParameters ? true : undefined);
  put("quantizations", list(r.quantizations));
  const price: JsonObject = { ...asObject(provider.max_price) };
  for (const [k, v] of [["prompt", r.maxPrompt], ["completion", r.maxCompletion]] as const) {
    if (v == null) delete price[k];
    else price[k] = v;
  }
  put("max_price", Object.keys(price).length ? price : undefined);
  if (Object.keys(provider).length) out.provider = provider;
  else delete out.provider;
  const models = list(r.models);
  if (models) out.models = models;
  else delete out.models;
  return Object.keys(out).length ? out : null;
}

/** A provider OpenRouter can route to, as `GET /providers` lists it. */
export interface RouteProvider {
  slug: string;
  name: string;
}

/** One provider serving the chosen model. */
export interface ModelEndpoint {
  provider_name: string;
  tag?: string;
  quantization?: string;
}

export interface Suggestion {
  value: string;
  label: string;
  /** Serves the chosen model. */
  serves: boolean;
  detail?: string;
}

const norm = (s: string) => s.toLowerCase().replace(/[^a-z0-9]/g, "");

/**
 * Candidates for `order` / `only` / `ignore`: the model's own endpoints first (by tag, e.g.
 * `deepinfra/fp8`, when they have one), then every other provider, filtered by `query` and
 * leaving out `taken`.
 */
export function suggestions(providers: RouteProvider[], endpoints: ModelEndpoint[], query: string, taken: string[]): Suggestion[] {
  const q = norm(query);
  const used = new Set(taken.map((t) => t.toLowerCase()));
  const out: Suggestion[] = [];
  const seen = new Set<string>();
  const add = (s: Suggestion) => {
    const key = s.value.toLowerCase();
    if (seen.has(key) || used.has(key)) return;
    if (q && !norm(s.value).includes(q) && !norm(s.label).includes(q)) return;
    seen.add(key);
    out.push(s);
  };
  const servingNames = new Set(endpoints.map((e) => norm(e.provider_name)));
  for (const e of endpoints) {
    const match = providers.find((p) => norm(p.name) === norm(e.provider_name));
    const value = e.tag ?? match?.slug ?? e.provider_name.toLowerCase();
    add({ value, label: e.provider_name, serves: true, detail: e.quantization });
  }
  for (const p of providers) {
    const serves = servingNames.has(norm(p.name));
    add({ value: p.slug, label: p.name, serves });
  }
  return out;
}

/** Splits typed text on commas, for free entry. */
export const splitEntries = (raw: string): string[] => raw.split(",").map((s) => s.trim()).filter(Boolean);
