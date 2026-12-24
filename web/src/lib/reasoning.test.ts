import assert from "node:assert/strict";
import { test } from "node:test";
import type { ThinkingInfo } from "../api/modelCatalog.ts";
import { REASONING_EFFORTS, reasoningChoices } from "./reasoning.ts";

const names = (info: ThinkingInfo | undefined) => reasoningChoices(info, "default").options.map((o) => o.name);

test("every level is offered until the model is known", () => {
  assert.deepEqual(names(undefined), [...REASONING_EFFORTS]);
  assert.equal(reasoningChoices(undefined, "xhigh").value, "xhigh");
});

test("a level the model lacks shows as what is sent instead", () => {
  const info: ThinkingInfo = {
    options: ["low", "medium", "high"],
    switch: false,
    sent: { off: "low", minimal: "low", low: "low", medium: "medium", high: "high", xhigh: "high", max: "high" },
  };
  assert.deepEqual(names(info), ["default", "low", "medium", "high"]);
  assert.deepEqual([reasoningChoices(info, "max").value, reasoningChoices(info, "max").replaced], ["high", "max"]);
  assert.deepEqual([reasoningChoices(info, "off").value, reasoningChoices(info, "off").replaced], ["low", "off"]);
  assert.equal(reasoningChoices(info, "high").replaced, undefined);
  assert.equal(reasoningChoices(info, "default").value, "default");
});

test("a model with only a switch is on or off", () => {
  const info: ThinkingInfo = {
    options: ["off", "medium"],
    switch: true,
    sent: { off: "off", minimal: "medium", low: "medium", medium: "medium", high: "medium", xhigh: "medium", max: "medium" },
  };
  assert.deepEqual(names(info), ["default", "off", "on"]);
  const high = reasoningChoices(info, "high");
  assert.deepEqual([high.name, high.value, high.replaced], ["on", "medium", undefined]);
});

test("a model that does not think leaves nothing to choose", () => {
  const info: ThinkingInfo = { options: [], switch: false, sent: { high: "default" } };
  assert.deepEqual(names(info), ["default"]);
  assert.equal(reasoningChoices(info, "high").value, "default");
});
