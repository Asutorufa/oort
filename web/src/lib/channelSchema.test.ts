import assert from "node:assert/strict";
import { test } from "node:test";
import { isEnvRef, parseField, schemaFields } from "./channelSchema.ts";

const schema = {
  type: "object",
  required: ["dir"],
  properties: {
    dir: { type: "string", title: "Folder" },
    token: { type: "string", "x-secret": true },
    poll_ms: { type: "integer", default: 200 },
    ratio: { type: "number" },
    format: { type: "string", enum: ["plain", "markdown"] },
    echo: { type: "boolean" },
  },
};

test("each property becomes the field its schema asks for", () => {
  const f = schemaFields(schema)!;
  assert.deepEqual(
    f.map((x) => [x.key, x.kind, x.title, x.required]),
    [
      ["dir", "text", "Folder", true],
      ["token", "secret", "token", false],
      ["poll_ms", "number", "poll_ms", false],
      ["ratio", "number", "ratio", false],
      ["format", "enum", "format", false],
      ["echo", "boolean", "echo", false],
    ],
  );
  assert.deepEqual(f[4].options, ["plain", "markdown"]);
  assert.equal(schemaFields({ type: "object" }), null, "no properties: the JSON editor");
  assert.equal(schemaFields({ type: "object", properties: {} }), null);
});

test("typed text turns into values", () => {
  const [dir, token, poll, ratio] = schemaFields(schema)!;
  assert.equal(parseField(dir, ""), null, "required");
  assert.equal(parseField(token, " "), undefined, "optional: removed");
  assert.equal(parseField(token, " env:BOT_TOKEN "), "env:BOT_TOKEN");
  assert.equal(parseField(poll, "250"), 250);
  assert.equal(parseField(poll, "2.5"), null, "integers only");
  assert.equal(parseField(ratio, "2.5"), 2.5);
  assert.equal(parseField(ratio, "x"), null);
  assert.equal(isEnvRef("env:TELEGRAM_TOKEN"), true);
  assert.equal(isEnvRef("env:"), false);
  assert.equal(isEnvRef("plain"), false);
});
