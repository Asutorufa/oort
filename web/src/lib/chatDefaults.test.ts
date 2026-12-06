import assert from "node:assert/strict";
import { test } from "node:test";
import {
  CHAT_DEFAULTS_KEY,
  currentWorkspace,
  emptyChatDefaults,
  loadChatDefaults,
  parseChatDefaults,
  reconcileChatDefaults,
  saveChatDefaults,
  updateChatDefaults,
  type ChatDefaults,
} from "./chatDefaults.ts";

function memoryStore(init: Record<string, string> = {}) {
  const m = new Map(Object.entries(init));
  return {
    map: m,
    getItem: (k: string) => m.get(k) ?? null,
    setItem: (k: string, v: string) => void m.set(k, v),
    removeItem: (k: string) => void m.delete(k),
  };
}

const sample = (): ChatDefaults => ({
  ...emptyChatDefaults(),
  providerId: "p1",
  model: "m1",
  acpAgentId: "a1",
  presetId: "pre1",
  groups: ["core_ux", "workspace"],
  serverIds: ["s1", "s2"],
  skillIds: ["k1", "k2"],
  visuals: "minimal",
  wsMode: "project",
  projectId: "proj1",
  workspaceHost: "h1",
  workspaces: { "": "/local", h1: "/remote" },
  isolateWorktree: true,
});

test("round-trips every setting", () => {
  const store = memoryStore();
  saveChatDefaults(sample(), store);
  assert.deepEqual(loadChatDefaults(store), sample());
  assert.equal(currentWorkspace(sample()), "/remote");
});

test("starts from defaults and survives corrupt or partial data", () => {
  assert.deepEqual(loadChatDefaults(memoryStore()), emptyChatDefaults());
  assert.deepEqual(parseChatDefaults("{not json"), emptyChatDefaults());
  assert.deepEqual(parseChatDefaults("[1,2]"), emptyChatDefaults());
  const d = parseChatDefaults(JSON.stringify({ model: "x", visuals: "loud", serverIds: ["s", 3], wsMode: 1 }));
  assert.equal(d.model, "x");
  assert.equal(d.visuals, "auto");
  assert.deepEqual(d.serverIds, ["s"]);
  assert.equal(d.wsMode, "none");
});

test("migrates the old scattered keys once and removes them", () => {
  const store = memoryStore({
    "oort.projectId": "proj9",
    "oort.groups": '["memory"]',
    "oort.workspace": "/w",
    "oort.workspaceHost": "h2",
    "oort.visuals": "off",
    "oort.acpAgentId": "a9",
    "oort.isolateWorktree": "1",
  });
  const d = loadChatDefaults(store);
  assert.equal(d.projectId, "proj9");
  assert.equal(d.wsMode, "project");
  assert.deepEqual(d.groups, ["memory"]);
  assert.equal(currentWorkspace(d), "/w");
  assert.equal(d.visuals, "off");
  assert.equal(d.acpAgentId, "a9");
  assert.equal(d.isolateWorktree, true);
  assert.deepEqual([...store.map.keys()], [CHAT_DEFAULTS_KEY]);
});

test("updateChatDefaults merges into what is saved", () => {
  const store = memoryStore();
  saveChatDefaults(sample(), store);
  const next = updateChatDefaults({ workspaceHost: "", wsMode: "single", projectId: null }, store);
  assert.equal(next.model, "m1");
  assert.equal(currentWorkspace(loadChatDefaults(store)), "/local");
});

test("reconcile leaves everything alone until the lists load", () => {
  const d = sample();
  assert.equal(reconcileChatDefaults(d, {}), d);
  assert.equal(reconcileChatDefaults(d, { servers: null, skills: undefined }), d);
});

test("reconcile keeps live items and returns the same object", () => {
  const d = sample();
  const live = {
    providers: [{ id: "p1", is_enabled: true }],
    servers: [
      { id: "s1", is_enabled: true },
      { id: "s2", is_enabled: true },
    ],
    skills: [{ id: "k1" }, { id: "k2" }],
    projects: [{ id: "proj1" }],
    presets: [{ id: "pre1" }],
    agents: [{ id: "a1", enabled: true }],
  };
  assert.equal(reconcileChatDefaults(d, live), d);
});

test("reconcile drops deleted or disabled items and falls back to defaults", () => {
  const r = reconcileChatDefaults(sample(), {
    providers: [{ id: "p1", is_enabled: false }, { id: "p2", is_enabled: true }],
    servers: [
      { id: "s1", is_enabled: true },
      { id: "s2", is_enabled: false },
    ],
    skills: [{ id: "k2" }],
    projects: [],
    presets: [],
    agents: [{ id: "a1", enabled: false }],
  });
  assert.equal(r.providerId, "");
  assert.equal(r.model, "", "a model of a missing provider is not kept");
  assert.equal(r.acpAgentId, null);
  assert.equal(r.presetId, null);
  assert.equal(r.projectId, null);
  assert.equal(r.wsMode, "none");
  assert.deepEqual(r.serverIds, ["s1"]);
  assert.deepEqual(r.skillIds, ["k2"]);
  // Unrelated choices are kept.
  assert.deepEqual(r.groups, ["core_ux", "workspace"]);
  assert.equal(r.visuals, "minimal");
});

test("a preset is remembered, and custom choices made after clearing it win", () => {
  const store = memoryStore();
  saveChatDefaults({ ...sample(), presetId: "pre1" }, store);
  // The user clears the preset and picks their own model and tools.
  updateChatDefaults({ presetId: null, model: "custom", serverIds: ["s1"] }, store);
  const d = loadChatDefaults(store);
  assert.equal(d.presetId, null);
  assert.equal(d.model, "custom");
  assert.deepEqual(d.serverIds, ["s1"]);
});
