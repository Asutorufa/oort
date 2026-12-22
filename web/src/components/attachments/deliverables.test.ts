import assert from "node:assert/strict";
import { test } from "node:test";
import { formatBytes, formatTime, parseDelivered, referencesIn } from "./deliverables.ts";
import { officeFormatOf, resolveRenderer } from "./registry.ts";

const file = { attachment_id: "att_01ab", filename: "a.png", mime_type: "image/png", size_bytes: 10 };

test("reads the reference lines of a tool result", () => {
  const line = `<oort_attachment>${JSON.stringify(file)}</oort_attachment>`;
  assert.deepEqual(referencesIn(`[image: image/png]\n${line}\n${line}`), [file, file]);
  // Not on its own line, or not a reference.
  assert.deepEqual(referencesIn(`see ${line}`), []);
  assert.deepEqual(referencesIn("<oort_attachment>{}</oort_attachment>"), []);
});

test("rejects ids that are not attachment ids", () => {
  assert.equal(parseDelivered(JSON.stringify({ ...file, attachment_id: "../x" })), null);
  assert.equal(parseDelivered("not json"), null);
});

test("accepts the files of private chats", () => {
  const priv = { ...file, attachment_id: "att_private_01ab" };
  assert.deepEqual(parseDelivered(JSON.stringify(priv)), priv);
});

test("picks a preview by type and falls back to the card", () => {
  assert.equal(resolveRenderer("image/png", "a.png").preview, "image");
  assert.equal(resolveRenderer("video/webm", "a.webm").preview, "video");
  assert.equal(resolveRenderer("application/pdf", "a").preview, "pdf");
  assert.deepEqual(resolveRenderer("application/octet-stream", "a"), { preview: "file", badge: "FILE" });
});

test("shows code and markup as source", () => {
  for (const [mime, name] of [
    ["text/x-rust", "a.rs"],
    ["text/typescript", "a.ts"],
    ["application/json", "a.json"],
    ["application/sql", "a.sql"],
    ["text/html", "a.html"],
  ]) {
    assert.equal(resolveRenderer(mime, name).preview, "code", mime);
  }
  // Never shown as an image: it could script the page.
  assert.deepEqual(resolveRenderer("image/svg+xml", "a.svg"), { preview: "code", badge: "SVG" });
  assert.equal(resolveRenderer("text/csv", "a.csv").preview, "file");
});

test("formats play times", () => {
  assert.equal(formatTime(2.4), "0:02");
  assert.equal(formatTime(75), "1:15");
  assert.equal(formatTime(3661), "1:01:01");
  assert.equal(formatTime(Number.NaN), "0:00");
  assert.equal(formatTime(Number.POSITIVE_INFINITY), "0:00");
});

test("formats sizes", () => {
  assert.equal(formatBytes(512), "512 B");
  assert.equal(formatBytes(48210), "47 KB");
  assert.equal(formatBytes(1.5 * 1024 * 1024), "1.5 MB");
});

test("Office documents open in the side pane; presentations stay download cards", () => {
  const OOXML = "application/vnd.openxmlformats-officedocument.";
  assert.deepEqual(resolveRenderer(`${OOXML}spreadsheetml.sheet`, "q3.xlsx"), { preview: "office", badge: "XLSX" });
  assert.deepEqual(resolveRenderer(`${OOXML}wordprocessingml.document`, "brief.docx"), { preview: "office", badge: "DOCX" });
  assert.equal(officeFormatOf(`${OOXML}spreadsheetml.sheet`, "q3.xlsx"), "xlsx");
  assert.equal(officeFormatOf(`${OOXML}wordprocessingml.document`, "brief.docx"), "docx");
  assert.equal(officeFormatOf(`${OOXML}presentationml.presentation`, "deck.pptx"), null);
  // The server tells OOXML from ZIP by its contents; a renamed archive is still an archive.
  assert.equal(officeFormatOf("application/zip", "fake.xlsx"), null);
});
