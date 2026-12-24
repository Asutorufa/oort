import assert from "node:assert/strict";
import { test } from "node:test";
import type { CatalogVendor } from "../../api/modelCatalog.ts";
import { catalogPreset } from "../../api/vendorCatalog.ts";
import { hostOf, popularVendors, searchVendors } from "./vendorSearch.ts";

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
const ids = (q: string) => searchVendors(all, q).map((v) => v.id);

test("vendors are found by name or id, the closest first", () => {
  assert.equal(ids("").length, 3);
  assert.deepEqual(ids("groq"), ["groq", "ai-groq-proxy"]);
  assert.deepEqual(ids("AI together"), ["togetherai"]);
  assert.deepEqual(ids("nothing"), []);
});

test("well-known vendors come first, and only those the catalog has", () => {
  assert.deepEqual(popularVendors(all).map((v) => v.id), ["groq", "togetherai"]);
  assert.equal(hostOf("https://api.groq.com/openai/v1"), "api.groq.com");
  assert.equal(hostOf("https://${ACCOUNT}.example/v1".replace("https://", "")), "${ACCOUNT}.example/v1");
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
