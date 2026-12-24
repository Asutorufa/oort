import type { CatalogVendor } from "../../api/modelCatalog";

/** Vendors with every word of `query` in their name or id; names that start with it come first. */
export function searchVendors(vendors: CatalogVendor[], query: string): CatalogVendor[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return vendors;
  const starts = (v: CatalogVendor) => [v.name, v.id].some((s) => s.toLowerCase().startsWith(words[0]));
  const found = vendors.filter((v) => words.every((w) => `${v.name} ${v.id}`.toLowerCase().includes(w)));
  return [...found.filter(starts), ...found.filter((v) => !starts(v))];
}

/** Shown first, in this order: the catalog itself has no measure of how known a vendor is. */
const POPULAR = ["mistral", "groq", "togetherai", "fireworks-ai", "cerebras", "perplexity", "huggingface", "nvidia", "deepinfra", "cohere", "siliconflow", "lmstudio"];

export const popularVendors = (vendors: CatalogVendor[]): CatalogVendor[] => POPULAR.flatMap((id) => vendors.find((v) => v.id === id) ?? []);

/** Where a vendor is reached, for telling apart those with alike names. */
export function hostOf(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}
