import assert from "node:assert/strict";
import { test } from "node:test";
import { isOpaqueFile, onlyNamesFiles, pastedFiles, sizeLimit } from "./uploads.ts";

const clipboard = (files: File[], text: string) =>
  ({
    items: files.map((f) => ({ kind: "file", type: f.type, getAsFile: () => f })),
    getData: (type: string) => (type === "text/plain" ? text : ""),
  }) as unknown as DataTransfer;

test("a file copied in a file manager does not bring its path along", () => {
  const file = new File(["x"], "my trace.tar.gz");
  for (const text of ["", "my trace.tar.gz", "/home/me/my trace.tar.gz", "file:///home/me/my%20trace.tar.gz\r\n", "C:\\tmp\\my trace.tar.gz"]) {
    assert.deepEqual(pastedFiles(clipboard([file], text)), { files: [file], keepText: false }, text);
  }
});

test("text of rich content next to a picture is kept", () => {
  const picture = new File(["x"], "image.png", { type: "image/png" });
  assert.equal(pastedFiles(clipboard([picture], "A cell\tAnother")).keepText, true);
  assert.equal(onlyNamesFiles("image.png\nand a caption", ["image.png"]), false);
  assert.deepEqual(pastedFiles(clipboard([], "just text")), { files: [], keepText: true });
});

test("only files the model is not shown are opaque", () => {
  for (const mime of ["application/gzip", "application/zip", "application/octet-stream", "audio/mpeg", "image/heic"]) assert.equal(isOpaqueFile(mime), true, mime);
  for (const mime of ["image/png", "application/pdf", "text/x-rust", "application/json"]) assert.equal(isOpaqueFile(mime), false, mime);
});

test("PDFs have the smaller limit", () => {
  assert.equal(sizeLimit({ name: "A.PDF", type: "" }), 10 * 1024 * 1024);
  assert.equal(sizeLimit({ name: "a.zip", type: "application/zip" }), 100 * 1024 * 1024);
});
