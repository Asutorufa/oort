import assert from "node:assert/strict";
import { test } from "node:test";
import { SessionAttention } from "./sessionAttention.ts";

function setup(unread: Set<string>, visible = true) {
  const read: string[] = [];
  const reports: [string | null, boolean][] = [];
  const a = new SessionAttention(
    {
      hasUnread: (id) => unread.has(id),
      markRead: async (id) => {
        read.push(id);
        unread.delete(id);
      },
      report: (s, v) => reports.push([s, v]),
    },
    visible,
  );
  return { a, read, reports };
}

test("opening and switching sessions reads only what is unread", () => {
  const { a, read, reports } = setup(new Set(["s1", "s2"]));
  a.setSession("s1");
  a.setSession("s1");
  a.setSession("s3");
  a.setSession("s2");
  assert.deepEqual(read, ["s1", "s2"]);
  assert.deepEqual(reports, [["s1", true], ["s3", true], ["s2", true]]);
});

test("a hidden tab reads nothing until it is shown again", () => {
  const unread = new Set(["s1"]);
  const { a, read, reports } = setup(unread, false);
  a.setSession("s1");
  assert.deepEqual(read, []);
  a.setVisible(true);
  assert.deepEqual(read, ["s1"]);
  a.setVisible(false);
  unread.add("s1");
  a.focused();
  assert.deepEqual(read, ["s1"], "hidden: the focus alone does not read");
  a.setVisible(true);
  assert.deepEqual(read, ["s1", "s1"]);
  assert.deepEqual(reports.at(-2), ["s1", false]);
});

test("the focus coming back, or news while watching, reads again", () => {
  const unread = new Set<string>();
  const { a, read } = setup(unread);
  a.setSession("s1");
  unread.add("s1");
  a.focused();
  unread.add("s1");
  a.poke();
  assert.deepEqual(read, ["s1", "s1"]);
});

test("heartbeats only while watching, and disposing clears the focus", () => {
  const { a, reports } = setup(new Set());
  a.heartbeat();
  assert.equal(reports.length, 0);
  a.setSession("s1");
  a.heartbeat();
  a.setVisible(false);
  a.heartbeat();
  a.dispose();
  assert.deepEqual(reports, [["s1", true], ["s1", true], ["s1", false], [null, false]]);
});
