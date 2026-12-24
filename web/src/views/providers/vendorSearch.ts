import type { CatalogVendor } from "../../api/modelCatalog";
import type { Vendor } from "../../api/types";
import type { VendorPreset } from "../../api/vendorCatalog";

/** A vendor as the dialog lists it. */
export interface VendorEntry {
  id: Vendor;
  name: string;
  /** What tells it apart from others: what a built-in one offers, where a catalog one is reached. */
  detail: string;
  builtin: boolean;
}

/** The built-in vendors with a tile of their own; the rest are in the dialog. */
const PINNED: Vendor[] = ["openai", "anthropic", "gemini", "openrouter", "custom"];
export const isPinned = (id: Vendor) => PINNED.includes(id);

/** All there is to look for: the built-in vendors, without "custom", and then the catalog's. */
export const vendorEntries = (presets: VendorPreset[], vendors: CatalogVendor[]): VendorEntry[] => [
  ...presets.filter((v) => v.id !== "custom").map((v) => ({ id: v.id, name: v.name, detail: v.sub, builtin: true })),
  ...vendors.map((v) => ({ id: v.id, name: v.name, detail: hostOf(v.base_url), builtin: false })),
];

/** Shown before the rest, in this order: the catalog itself has no measure of how known a vendor is. */
const POPULAR: Vendor[] = ["mistral", "groq", "togetherai", "fireworks-ai", "cerebras", "perplexity", "huggingface", "nvidia", "deepinfra", "cohere", "siliconflow", "lmstudio"];

export interface VendorSections {
  /** The built-in ones without a tile. */
  builtin: VendorEntry[];
  popular: VendorEntry[];
  rest: VendorEntry[];
}

/** What the dialog lists before anything is searched for; no vendor is in it twice. */
export function vendorSections(entries: VendorEntry[]): VendorSections {
  const listed = entries.filter((v) => !v.builtin);
  return {
    builtin: entries.filter((v) => v.builtin && !isPinned(v.id)),
    popular: POPULAR.flatMap((id) => listed.find((v) => v.id === id) ?? []),
    rest: listed.filter((v) => !POPULAR.includes(v.id)),
  };
}

/**
 * Every vendor, those with a tile included, that has each word of `query` in its name, id or (built-in
 * ones) description. Names that start with it come first, then those that have it, then descriptions.
 */
export function searchVendors(entries: VendorEntry[], query: string): VendorEntry[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const has = (text: string) => words.every((w) => text.toLowerCase().includes(w));
  const rank = (v: VendorEntry) => {
    const names = `${v.name} ${v.id}`;
    if (has(names)) return [v.name, v.id].some((s) => s.toLowerCase().startsWith(words[0] ?? "")) ? 0 : 1;
    return v.builtin && has(`${names} ${v.detail}`) ? 2 : 3;
  };
  const ranked = entries.map((v) => ({ v, rank: rank(v) }));
  // Stable: within a rank the built-in ones stay first.
  return ranked.filter((r) => r.rank < 3).sort((a, b) => a.rank - b.rank).map((r) => r.v);
}

function hostOf(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}
