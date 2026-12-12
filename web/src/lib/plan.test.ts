import assert from "node:assert/strict";
import { test } from "node:test";
import type { RawMessage, SessionDetail } from "../api/types.ts";
import { canPlan, diffPlans, draftOf, lastApproved, modeOf, moveStep, newStepId, parsePlan, parseReview, planMarkdown, reviewCounts, reviewRequest, trackerSteps, type ProposedPlan } from "./plan.ts";

const plan = parsePlan({
  title: "Split the store",
  steps: [
    { id: "a", title: "Move types", files: ["src/types.ts"] },
    { id: "b", title: "Update callers", verification: "npm test", optional: true },
  ],
  verification_commands: ["npm test"],
})!;

test("a partial plan is shown as far as it is written", () => {
  assert.equal(parsePlan({}), null);
  assert.equal(parsePlan("x"), null);
  const partial = parsePlan({ title: "T", steps: [{ title: "One" }, { id: "x" }, null] })!;
  assert.deepEqual(
    partial.steps.map((s) => [s.id, s.title]),
    [["step-1", "One"]],
  );
});

test("an untouched plan is approved without restating it", () => {
  assert.deepEqual(reviewRequest(plan, draftOf(plan), "approve"), { decision: "approve" });
  assert.equal(reviewCounts(plan, draftOf(plan)).changed, false);
});

test("the review holds only what the user changed", () => {
  const draft = { ...draftOf(plan), notes: { a: " keep exports ", b: "  ", gone: "x" }, skipped: ["b", "gone"], note: "be quick" };
  assert.deepEqual(reviewRequest(plan, draft, "revise"), {
    decision: "revise",
    step_notes: { a: "keep exports" },
    skipped_step_ids: ["b"],
    overall_note: "be quick",
  });
  assert.deepEqual(reviewCounts(plan, draft), { notes: 2, skipped: 1, active: 1, changed: true });
});

test("added, unnamed and moved steps", () => {
  const id = newStepId([...plan.steps, { id: "user-1", title: "x" }]);
  assert.equal(id, "user-2");
  const unnamed = { ...draftOf(plan), steps: [...plan.steps, { id, title: " " }] };
  assert.equal(reviewRequest(plan, unnamed, "approve").steps, undefined);
  const moved = { ...draftOf(plan), steps: moveStep(plan.steps, 0, 1) };
  assert.deepEqual(
    reviewRequest(plan, moved, "approve").steps?.map((s) => s.id),
    ["b", "a"],
  );
  assert.equal(moveStep(plan.steps, 0, 5), plan.steps);
});

test("versions are compared step by step", () => {
  const next: ProposedPlan = {
    ...plan,
    steps: [{ ...plan.steps[0], files: ["src/types.ts", "src/index.ts"] }, { id: "c", title: "Document it" }],
  };
  const review = parseReview(JSON.stringify({ status: "revision_requested", version: 1, plan: { ...plan, steps: [{ ...plan.steps[0], user_note: "keep exports" }, plan.steps[1]] } }));
  const diff = diffPlans(plan, review, next);
  assert.deepEqual(diff.changes.a, { kind: "revised", before: plan.steps[0], note: "keep exports", newFiles: ["src/index.ts"] });
  assert.equal(diff.changes.c.kind, "added");
  assert.deepEqual(
    diff.removed.map((s) => s.id),
    ["b"],
  );
  assert.deepEqual(diffPlans(plan, null, plan), { changes: {}, removed: [] });
});

const result = (seq: number, content: object): RawMessage => ({ seq, role: "tool", content: [{ kind: "tool_result", tool_call_id: `c${seq}`, name: "propose_plan", content: JSON.stringify(content), is_error: false }] }) as unknown as RawMessage;

test("the tracker starts from the plan approved last", () => {
  const approved = { status: "approved", version: 2, plan: { ...plan, steps: [{ ...plan.steps[0], status: "pending" }, { ...plan.steps[1], status: "skipped" }] } };
  const raw = [result(1, approved), result(3, { status: "revision_requested", version: 3, plan })];
  const found = lastApproved(raw)!;
  assert.equal(found.callId, "c1");
  assert.deepEqual(
    trackerSteps(found.review).map((s) => s.status),
    ["pending", "skipped"],
  );
  assert.equal(lastApproved([raw[1]]), null);
  assert.equal(parseReview("not json"), null);
});

test("Markdown for the clipboard keeps the review", () => {
  const text = planMarkdown(plan, { ...draftOf(plan), notes: { a: "careful" }, skipped: ["b"] });
  assert.match(text, /^# Split the store\n/);
  assert.match(text, /1\. \*\*Move types\*\*\n {3}- Files: `src\/types\.ts`\n {3}- Note: careful/);
  assert.match(text, /2\. ~~Update callers~~ _\(optional\)_/);
  assert.match(text, /## Verification\n- `npm test`/);
});

test("the mode of an external agent is its own", () => {
  const detail = (d: object) => ({ lineage: {}, ...d }) as unknown as SessionDetail;
  assert.equal(modeOf(detail({ session_mode: "plan" })), "plan");
  assert.equal(modeOf(detail({})), "act");
  const acp = (mode: string) => detail({ session_mode: "act", acp: { mode, modes: [{ id: "default" }, { id: "https://x/modes#plan" }] } });
  assert.equal(modeOf(acp("https://x/modes#plan")), "plan");
  assert.equal(modeOf(acp("default")), "act");
  assert.equal(canPlan(acp("default")), true);
  assert.equal(canPlan(detail({ acp: { modes: [] } })), false);
  assert.equal(canPlan(detail({ lineage: { parent_session_id: "p" } })), false);
});
