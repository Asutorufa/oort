import assert from "node:assert/strict";
import { test } from "node:test";
import { isColored } from "./logoColor.ts";

test("only logos with colors of their own keep them", () => {
  assert.ok(!isColored('<svg><path fill="currentColor" d="M0 0"/></svg>'));
  assert.ok(!isColored('<svg><path d="M0 0"/><path fill="#FFF" d="M1 1"/></svg>'));
  assert.ok(isColored('<svg><path style="fill:rgb(117,116,116)" d="M0 0"/></svg>'));
  assert.ok(isColored('<svg><image href="data:image/png;base64,AA"/></svg>'));
});
