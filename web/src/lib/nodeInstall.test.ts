import assert from "node:assert/strict";
import { test } from "node:test";
import { addressIssue, connectCommand, guessOs, installCommand } from "./nodeInstall.ts";

const COMMAND = "oort-node connect --server https://oort.example --token abc";

test("commands use the archive and install folder of each system", () => {
  assert.match(installCommand("linux"), /oort-node-linux-\$\(uname -m\)-musl\.tar\.gz/);
  assert.match(installCommand("macos"), /oort-node-macos-\$\(uname -m\)\.tar\.gz/);
  assert.match(installCommand("windows"), /oort-node-windows-x86_64\.zip/);
  assert.equal(connectCommand("linux", COMMAND, false), "~/.local/bin/oort-node connect --server https://oort.example --token abc");
  assert.equal(connectCommand("windows", COMMAND, false), '& "$env:LOCALAPPDATA\\oort-node\\oort-node.exe" connect --server https://oort.example --token abc');
  assert.equal(connectCommand("macos", COMMAND, true), "~/.local/bin/oort-node service install --server https://oort.example --token abc");
});

test("addresses the other machine cannot use safely are pointed out", () => {
  assert.equal(addressIssue("https://oort.example"), null);
  assert.equal(addressIssue("http://192.168.1.4:3000"), "insecure");
  assert.equal(addressIssue("http://127.0.0.1:3000"), "loopback");
  assert.equal(addressIssue("https://localhost:3000"), "loopback");
  assert.equal(addressIssue("http://[::1]:3000"), "loopback");
});

test("the tab starts on the system the browser runs on", () => {
  assert.deepEqual(["MacIntel", "Win32", "Linux x86_64"].map(guessOs), ["macos", "windows", "linux"]);
});
