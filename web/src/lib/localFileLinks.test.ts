import assert from "node:assert/strict";
import { test } from "node:test";
import { attachmentIdFromHref, parseContentDispositionFilename, parseLocalFileHref } from "./localFileLinks.ts";

test("parseLocalFileHref recognizes absolute, file://, and relative paths with optional line numbers", () => {
  assert.deepEqual(parseLocalFileHref("/home/wangtengteng/codes/kvm-ioeventfd-probe/main.go"), {
    path: "/home/wangtengteng/codes/kvm-ioeventfd-probe/main.go",
    line: undefined,
  });
  assert.deepEqual(parseLocalFileHref("/home/u/main.go:42"), { path: "/home/u/main.go", line: 42 });
  assert.deepEqual(parseLocalFileHref("/home/u/main.go:42:10"), { path: "/home/u/main.go", line: 42 });
  assert.deepEqual(parseLocalFileHref("/home/u/main.go#L18-L25"), { path: "/home/u/main.go", line: 18 });
  assert.deepEqual(parseLocalFileHref("file:///tmp/my%20dir/a.rs#L7"), { path: "/tmp/my dir/a.rs", line: 7 });
  assert.deepEqual(parseLocalFileHref("file://localhost/srv/probe.go:3"), { path: "/srv/probe.go", line: 3 });
  assert.deepEqual(parseLocalFileHref("file:///C:/repo/main.go#L9"), { path: "C:/repo/main.go", line: 9 });
  assert.deepEqual(parseLocalFileHref("C:\\repo\\main.go:12"), { path: "C:/repo/main.go", line: 12 });
  assert.deepEqual(parseLocalFileHref("./src/app.ts:5"), { path: "./src/app.ts", line: 5 });
  assert.deepEqual(parseLocalFileHref("crates/server/src/main.rs"), { path: "crates/server/src/main.rs", line: undefined });
});

test("parseLocalFileHref ignores web URLs, Oort routes, anchors, and traversal paths", () => {
  assert.equal(parseLocalFileHref("https://example.com/main.go"), null);
  assert.equal(parseLocalFileHref("http://172.16.50.230:5555/home/a.go"), null);
  assert.equal(parseLocalFileHref("mailto:a@b.com"), null);
  assert.equal(parseLocalFileHref("#section-1"), null);
  assert.equal(parseLocalFileHref("//example.com/a.go"), null);
  assert.equal(parseLocalFileHref("/api/attachments/att_123"), null);
  assert.equal(parseLocalFileHref("/s/share-token"), null);
  assert.equal(parseLocalFileHref("/home/u/../etc/passwd"), null);
  assert.equal(parseLocalFileHref("plainword"), null);
  assert.equal(parseLocalFileHref(undefined), null);
});

test("attachmentIdFromHref and parseContentDispositionFilename", () => {
  assert.equal(attachmentIdFromHref("/api/attachments/att_123?inline=1#L5"), "att_123");
  assert.equal(attachmentIdFromHref("/api/attachments/att%201"), "att 1");
  assert.equal(attachmentIdFromHref("https://example.com/api/attachments/att_1"), null);

  assert.equal(
    parseContentDispositionFilename(`attachment; filename="probe.go"; filename*=UTF-8''%E6%B5%8B%E8%AF%95.go`),
    "测试.go",
  );
  assert.equal(parseContentDispositionFilename(`inline; filename="main.go"`), "main.go");
  assert.equal(parseContentDispositionFilename("inline"), undefined);
  assert.equal(parseContentDispositionFilename(null), undefined);
});
