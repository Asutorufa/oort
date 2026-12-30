import assert from "node:assert/strict";
import { test } from "node:test";
import { baseName, breadcrumbs, expand, isWithin, stripSlash } from "../components/workspace/paths.ts";
import { nodeIdOf, nodePlace, placeOfRoot, placeOfSession, placeUri, rootPlace, sessionPlace, sshIdOf } from "./place.ts";

test("a place is this machine, an SSH host or a node", () => {
  const node = nodePlace("n1");
  assert.deepEqual([sshIdOf(""), nodeIdOf("")], [null, null]);
  assert.deepEqual([sshIdOf("h1"), nodeIdOf("h1")], ["h1", null]);
  assert.deepEqual([sshIdOf(node), nodeIdOf(node)], [null, "n1"]);
  assert.equal(placeOfRoot({ ssh_host_id: "h1" }), "h1");
  assert.equal(placeOfSession({ remote_node_id: "n1" }), node);
  assert.equal(placeOfSession({}), "");
  assert.deepEqual(sessionPlace(node), { workspace_ssh_host_id: undefined, remote_node_id: "n1" });
  assert.deepEqual(rootPlace("h1"), { ssh_host_id: "h1", remote_node_id: null });
});

test("remote folders are written as URIs", () => {
  assert.equal(placeUri("", "x", "/srv"), "/srv");
  assert.equal(placeUri("h1", "gpu", "~/a"), "ssh://gpu/~/a");
  assert.equal(placeUri(nodePlace("n1"), "win", "C:/a"), "node://win/C:/a");
});

test("a folder is within a root by whole names", () => {
  assert.deepEqual([isWithin("/srv/a", "/srv/a"), isWithin("/srv/a/b", "/srv/a"), isWithin("/srv/ab", "/srv/a"), isWithin("/srv", "/srv/a"), isWithin("C:/x", "C:/")], [true, true, false, false, true]);
});

test("folders of a Windows node keep their drive", () => {
  assert.deepEqual(breadcrumbs("C:/Users/me", null), [
    { label: "C:", path: "C:/" },
    { label: "Users", path: "C:/Users" },
    { label: "me", path: "C:/Users/me" },
  ]);
  assert.deepEqual(breadcrumbs("C:/", null), [{ label: "C:", path: "C:/" }]);
  assert.equal(stripSlash("C:/"), "C:/");
  assert.equal(expand("D:/x/", null), "D:/x");
  assert.equal(baseName("C:/x/y/"), "y");
  assert.deepEqual(breadcrumbs("/a", null), [
    { label: "/", path: "/" },
    { label: "a", path: "/a" },
  ]);
});
