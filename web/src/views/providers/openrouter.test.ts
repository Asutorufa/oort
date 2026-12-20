import assert from "node:assert/strict";
import test from "node:test";
import { editText, extraBodyText, getPath, parseExtraBody, setPath } from "./extraBody.ts";
import { EMPTY_ROUTING, readRouting, splitEntries, suggestions, writeRouting } from "./openrouter.ts";

test("routing round-trips and keeps the person's other keys", () => {
  const body = { transforms: ["middle-out"], provider: { custom_flag: 1, sort: "price" } };
  const r = readRouting(body);
  assert.equal(r.sort, "price");
  assert.equal(r.allowFallbacks, true);
  const next = writeRouting(body, {
    ...r,
    order: ["anthropic", " openai ", "anthropic"],
    allowFallbacks: false,
    dataCollection: "deny",
    zdr: true,
    quantizations: ["fp8"],
    maxPrompt: 1,
    models: ["openai/gpt-x"],
  });
  assert.deepEqual(next, {
    transforms: ["middle-out"],
    provider: {
      custom_flag: 1,
      sort: "price",
      order: ["anthropic", "openai"],
      allow_fallbacks: false,
      data_collection: "deny",
      zdr: true,
      quantizations: ["fp8"],
      max_price: { prompt: 1 },
    },
    models: ["openai/gpt-x"],
  });
  assert.deepEqual(readRouting(next), { ...r, order: ["anthropic", "openai"], allowFallbacks: false, dataCollection: "deny", zdr: true, quantizations: ["fp8"], maxPrompt: 1, models: ["openai/gpt-x"] });
});

test("defaults and empty fields are removed, down to nothing", () => {
  const body = { provider: { sort: "latency", order: ["x"], max_price: { prompt: 2, request: 5 } }, models: ["a/b"] };
  assert.deepEqual(writeRouting(body, { ...readRouting(body), maxPrompt: null }), {
    provider: { sort: "latency", order: ["x"], max_price: { request: 5 } },
    models: ["a/b"],
  });
  // An unknown price key is the person's: it stays.
  assert.deepEqual(writeRouting(body, { ...EMPTY_ROUTING }), { provider: { max_price: { request: 5 } } });
  assert.equal(writeRouting({ provider: { sort: "price" }, models: ["a/b"] }, { ...EMPTY_ROUTING }), null);
  assert.equal(extraBodyText(writeRouting({ provider: {} }, EMPTY_ROUTING)), "");
  assert.deepEqual(writeRouting({ temperature_hint: 1, provider: { sort: "price" } }, EMPTY_ROUTING), { temperature_hint: 1 });
});

test("hand-written text reads back, junk is ignored", () => {
  const { value } = parseExtraBody('{"provider":{"sort":"fast","order":["a",3,""],"zdr":"yes","max_price":{"prompt":-1}}}');
  const r = readRouting(value);
  assert.equal(r.sort, null);
  assert.deepEqual(r.order, ["a"]);
  assert.equal(r.zdr, false);
  assert.equal(r.maxPrompt, null);
  assert.deepEqual(parseExtraBody("[1]"), { value: null, error: true });
  assert.deepEqual(parseExtraBody("  "), { value: null, error: false });
});

test("paths set and clean up after themselves", () => {
  const body = { text: { format: { type: "text" } } };
  const withV = setPath(body, ["text", "verbosity"], "low");
  assert.deepEqual(withV, { text: { format: { type: "text" }, verbosity: "low" } });
  assert.equal(getPath(withV, ["text", "verbosity"]), "low");
  assert.deepEqual(setPath(withV, ["text", "verbosity"], undefined), body);
  assert.equal(setPath({ generationConfig: { mediaResolution: "X" } }, ["generationConfig", "mediaResolution"], undefined), null);
  // Text that does not parse is never rewritten.
  assert.equal(editText("{oops", (b) => setPath(b, ["a"], 1)), "{oops");
  assert.equal(editText("", (b) => setPath(b, ["a"], 1)), '{\n  "a": 1\n}');
});

test("suggestions put the model's providers first and skip chosen ones", () => {
  const providers = [
    { slug: "together", name: "Together" },
    { slug: "deepinfra", name: "DeepInfra" },
    { slug: "openai", name: "OpenAI" },
  ];
  const endpoints = [{ provider_name: "DeepInfra", tag: "deepinfra/fp8", quantization: "fp8" }, { provider_name: "Together" }];
  const s = suggestions(providers, endpoints, "", ["together"]);
  assert.deepEqual(s.map((x) => [x.value, x.serves]), [["deepinfra/fp8", true], ["deepinfra", true], ["openai", false]]);
  assert.deepEqual(suggestions(providers, [], "open", []).map((x) => x.value), ["openai"]);
  assert.deepEqual(splitEntries(" a, ,b ,"), ["a", "b"]);
});
