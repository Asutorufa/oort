import assert from "node:assert/strict";
import { test } from "node:test";
import type { CatalogVendor } from "../../api/modelCatalog.ts";
import { catalogPreset, VENDOR_PRESETS } from "../../api/vendorCatalog.ts";
import { isPinned, searchVendors, vendorEntries, vendorSections } from "./vendorSearch.ts";

const vendor = (id: string, name: string): CatalogVendor => ({
  id,
  name,
  base_url: `https://${id}.example/v1`,
  kinds: ["openai_compatible"],
  env: null,
  doc: null,
  default_model: null,
});
const all = [vendor("ai-groq-proxy", "AI Groq Proxy"), vendor("groq", "Groq"), vendor("togetherai", "Together AI")];
const entries = vendorEntries(VENDOR_PRESETS, all);
const ids = (q: string) => searchVendors(entries, q).map((v) => v.id);

test("vendors are found by name or id, the closest first", () => {
  assert.deepEqual(ids("groq"), ["groq", "ai-groq-proxy"]);
  assert.deepEqual(ids("AI together"), ["togetherai"]);
  assert.deepEqual(ids("nothing"), []);
});

test("built-in vendors are found too, those with a tile included", () => {
  assert.deepEqual(ids("openai"), ["openai", "azure"]);
  assert.deepEqual(ids("deep"), ["deepseek"]);
  // By what they are known for, after names that match.
  assert.deepEqual(ids("claude"), ["anthropic"]);
  assert.deepEqual(ids("router"), ["openrouter"]);
  assert.deepEqual(ids("custom"), []);
});

test("the list starts with the built-in vendors that have no tile", () => {
  const pinned = VENDOR_PRESETS.filter((v) => isPinned(v.id));
  assert.deepEqual(pinned.map((v) => v.id), ["openai", "anthropic", "gemini", "openrouter", "custom"]);
  const { builtin, popular, rest } = vendorSections(entries);
  assert.deepEqual(
    [...pinned.map((v) => v.id), ...builtin.map((v) => v.id)].sort(),
    VENDOR_PRESETS.map((v) => v.id).sort(),
  );
  assert.deepEqual(popular.map((v) => [v.id, v.detail]), [["groq", "groq.example"], ["togetherai", "togetherai.example"]]);
  assert.deepEqual(rest.map((v) => v.id), ["ai-groq-proxy"]);
});

test("a catalog vendor is set up like a built-in one", () => {
  const preset = catalogPreset({ ...all[1], kinds: ["anthropic", "openai_compatible"] });
  assert.deepEqual(
    preset.protocols.map((p) => [p.kind, p.recommended, p.defaultBaseUrl]),
    [
      ["anthropic", true, "https://groq.example/v1"],
      ["openai_compatible", false, "https://groq.example/v1"],
    ],
  );
  assert.ok(!preset.baseRequired);
});
