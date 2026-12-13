import assert from "node:assert/strict";
import test from "node:test";
import { duration, readCron, usd, weekday, withCadence, zoned } from "./cadence.ts";

test("reads the plain shapes", () => {
  assert.deepEqual(readCron("30 8 * * 1-5"), { kind: "weekdays", time: "08:30", day: 1 });
  assert.equal(readCron("0 * * * *").kind, "hourly");
  assert.equal(readCron("5 7 * * *").time, "07:05");
  assert.deepEqual(readCron("0 9 * * MON"), { kind: "weekly", time: "09:00", day: 1 });
  assert.equal(readCron("0 9 * * 7").day, 0);
  for (const c of ["*/5 * * * *", "0 9 1 * *", "0 9 * * 1,3", "0 9-17 * * *", "", "0 9 * *"]) assert.equal(readCron(c).kind, "custom", c);
});

test("another cadence keeps the time", () => {
  assert.equal(withCadence("30 8 * * 1-5", "daily"), "30 8 * * *");
  assert.equal(withCadence("30 8 * * 3", "weekly"), "30 8 * * 3");
  assert.equal(withCadence("30 8 * * 1-5", "hourly"), "30 * * * *");
  assert.equal(withCadence("*/5 * * * *", "weekdays"), "0 9 * * 1-5");
});

test("formats", () => {
  assert.equal(weekday(1, "en"), "Monday");
  assert.equal(zoned("2024-12-02T23:30:00Z", "Asia/Tokyo", "en", { hour: "2-digit", minute: "2-digit", hourCycle: "h23" }), "08:30");
  assert.equal(zoned("x", "Nope/Zone", "en", {}), "x");
  assert.equal(duration("2024-01-01T00:00:00Z", "2024-01-01T00:03:05Z"), "3m 05s");
  assert.equal(usd(0.004), "<$0.01");
  assert.equal(usd(0.04), "$0.04");
});
