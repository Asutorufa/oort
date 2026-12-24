import assert from "node:assert/strict";
import { test } from "node:test";
import { Answers } from "./answers.ts";

test("each thing is asked once and then at hand", async () => {
  const answers = new Answers<number>();
  let asked = 0;
  const load = async () => ++asked;
  const first = answers.ask("a", load);
  assert.equal(answers.get("a"), undefined);
  assert.equal(answers.ask("a", load), first);
  assert.equal(await first, 1);
  assert.equal(answers.get("a"), 1);
  assert.equal(asked, 1);
});

test("a failure is asked again", async () => {
  const answers = new Answers<number>();
  await assert.rejects(answers.ask("a", () => Promise.reject(new Error("offline"))));
  assert.ok(!answers.has("a"));
  assert.equal(await answers.ask("a", async () => 2), 2);
});

test("an answer forgotten on its way is not kept", async () => {
  const answers = new Answers<string>();
  let finish: (value: string) => void = () => {};
  const old = answers.ask("a", () => new Promise((resolve) => (finish = resolve)));
  answers.forget();
  const fresh = answers.ask("a", async () => "new");
  finish("old");
  assert.equal(await old, "old");
  await fresh;
  assert.equal(answers.get("a"), "new");
});
