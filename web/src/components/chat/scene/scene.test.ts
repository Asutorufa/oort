import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { checkHotspots, MAX_HOTSPOT_SIDE, MAX_HOTSPOTS, velocity } from "./bridge.ts";
import { castOf } from "./cast.ts";
import { allScenes, inSeason, parsePreference, pickScene, sceneFor, SCENES, type Scene } from "./scenes.ts";

const on = (month: number, date: number) => new Date(2026, month - 1, date, 12);

describe("seasons", () => {
  it("include both ends", () => {
    for (const [m, d, want] of [[3, 19, false], [3, 20, true], [4, 1, true], [4, 15, true], [4, 16, false]] as const)
      assert.equal(inSeason("03-20..04-15", on(m, d)), want, `${m}-${d}`);
  });

  it("run over New Year", () => {
    for (const [m, d, want] of [[12, 14, false], [12, 15, true], [12, 31, true], [1, 1, true], [1, 10, true], [1, 11, false], [7, 1, false]] as const)
      assert.equal(inSeason("12-15..01-10", on(m, d)), want, `${m}-${d}`);
  });

  it("go by the calendar of the device", () => {
    assert.equal(inSeason("12-15..12-15", new Date(2026, 11, 15, 0, 0, 0)), true);
    assert.equal(inSeason("12-15..12-15", new Date(2026, 11, 15, 23, 59, 59)), true);
  });

  it("never come when malformed", () => {
    for (const s of ["", "12-15", "12-15..", "13-01..01-10", "02-30..03-01", "1-1..2-2", "12-15..01-10..02-01", "always"])
      assert.equal(inSeason(s, on(1, 1)), false, s);
  });
});

describe("sceneFor", () => {
  it("lets a bot have its own scene, or none", () => {
    assert.equal(sceneFor("own", "off"), "own");
    assert.equal(sceneFor("winter-snow", "off"), "winter-snow");
    assert.equal(sceneFor("off", "auto"), "off");
    assert.equal(sceneFor("plugin:oort-rainy-day/rain", "auto"), "plugin:oort-rainy-day/rain");
  });

  it("follows the user where the bot has none", () => {
    for (const none of [undefined, null, ""]) assert.equal(sceneFor(none, "auto"), "auto");
    assert.equal(sceneFor("gone-scene", "auto"), "off");
  });
});

describe("castOf", () => {
  const mia = { id: "a1", name: "mia", display_name: "Mia", avatar_kind: "emoji", avatar_ref: "🌿" };

  it("gives a bot its face", () => {
    assert.equal(castOf(mia).face, "🌿");
    assert.equal(castOf({ ...mia, avatar_kind: "icon", avatar_ref: "calendar" }).face, "📅");
    for (const plain of [{ avatar_kind: "image", avatar_ref: "/api/x" }, { avatar_kind: "icon", avatar_ref: "gone" }, { avatar_ref: null }]) assert.equal(castOf({ ...mia, ...plain }).face, "M");
  });

  it("knows a bot by its id, whatever it is called", () => {
    assert.equal(castOf(mia).seed, castOf({ ...mia, display_name: "Leo" }).seed);
    assert.notEqual(castOf(mia).seed, castOf({ ...mia, id: "a2" }).seed);
  });
});

describe("pickScene", () => {
  const scene = (id: string, schedule?: string) => ({ id, schedule }) as unknown as Scene;

  it("follows the preference", () => {
    assert.equal(pickScene("off", on(1, 1)), null);
    assert.equal(pickScene("winter-snow", on(7, 1))?.id, "winter-snow");
    assert.equal(pickScene("auto", on(7, 1), [scene("a", "12-01..02-29")]), null);
  });

  it("changes with the seasons, and has exactly one for every day", () => {
    const seen = [[2, 29], [3, 1], [5, 31], [6, 1], [8, 31], [9, 1], [11, 30], [12, 1], [1, 1]].map(([m, d]) => pickScene("auto", new Date(2028, m - 1, d))?.id);
    assert.deepEqual(seen, ["winter-snow", "spring-sakura", "spring-sakura", "summer-water", "summer-water", "autumn-leaves", "autumn-leaves", "winter-snow", "winter-snow"]);
    for (let i = 1; i <= 366; i++) assert.equal(SCENES.filter((s) => inSeason(s.schedule!, new Date(2028, 0, i))).length, 1, `day ${i}`);
  });

  it("takes the first when seasons overlap, and none without a season", () => {
    const list = [scene("always"), scene("a", "01-01..12-31"), scene("b", "06-01..06-30")];
    assert.equal(pickScene("auto", on(6, 2), list)?.id, "a");
  });

  it("reads an unknown saved value as off", () => {
    assert.deepEqual(["auto", "winter-snow", "off", "gone", "", null].map(parsePreference), ["auto", "winter-snow", "off", "off", "off", "off"]);
  });
});

describe("scenes of plugins", () => {
  const url = (plugin: string, id: string) => `/${plugin}/${id}`;
  const rain = { plugin_id: "weather", id: "rain", name: "Rain", schedule: "06-07..07-20" };

  it("can be chosen, and are saved also while their plugin is off", () => {
    const saved = parsePreference("plugin:weather/rain");
    assert.equal(saved, "plugin:weather/rain");
    assert.deepEqual(pickScene(saved, on(1, 1), allScenes([rain], url))?.page, { url: "/weather/rain", name: "Rain" });
    assert.equal(pickScene(saved, on(1, 1), allScenes([], url)), null);
  });

  it("come before the built-in ones in their season only", () => {
    const auto = (scenes: Parameters<typeof allScenes>[0], m: number, d: number) => pickScene("auto", on(m, d), allScenes(scenes, url))?.id;
    assert.equal(auto([rain], 6, 6), "summer-water");
    assert.equal(auto([rain], 6, 7), "plugin:weather/rain");
    assert.equal(auto([{ ...rain, schedule: null }], 6, 7), "summer-water");
  });

  it("have no other names than ids", () => {
    for (const bad of ["plugin:", "plugin:a", "plugin:a/", "plugin:a/b/c", "plugin:../x", "plugin:A/b", "x plugin:a/b"]) assert.equal(parsePreference(bad), "off", bad);
  });
});

describe("checkHotspots", () => {
  const stage = { w: 800, h: 600 };
  const spot = (over: object = {}) => ({ id: "a", x: 10, y: 20, w: 40, h: 50, label: "Throw", ...over });

  it("keeps a good one", () => {
    assert.deepEqual(checkHotspots([spot()], stage), [{ ...spot(), cursor: "pointer" }]);
  });

  it("limits how many and how large they are", () => {
    const many = Array.from({ length: 50 }, (_, i) => spot({ id: `s${i}`, x: 0, y: 0, w: 5000, h: 5000 }));
    const out = checkHotspots(many, stage);
    assert.equal(out.length, MAX_HOTSPOTS);
    for (const h of out) assert.deepEqual([h.w, h.h], [MAX_HOTSPOT_SIDE, MAX_HOTSPOT_SIDE]);
  });

  it("cuts them to the stage and drops what is outside", () => {
    assert.deepEqual(checkHotspots([spot({ x: -10, y: 580 })], stage).map(({ x, y, w, h }) => [x, y, w, h]), [[0, 580, 30, 20]]);
    assert.deepEqual(checkHotspots([spot({ x: 800 }), spot({ y: -50 }), spot({ w: 0 }), spot({ h: -5 })], stage), []);
  });

  it("drops what is not a hotspot", () => {
    const bad = [null, 3, "x", {}, spot({ id: "" }), spot({ id: 4 }), spot({ label: " " }), spot({ label: undefined }), spot({ x: NaN }), spot({ w: Infinity }), spot({ y: "1" })];
    for (const item of bad) assert.deepEqual(checkHotspots([item], stage), []);
    for (const items of [undefined, null, {}, "ab"]) assert.deepEqual(checkHotspots(items, stage), []);
    assert.equal(checkHotspots([spot(), spot()], stage).length, 1, "an id counts once");
  });

  it("cleans the label and the cursor", () => {
    const [h] = checkHotspots([spot({ label: `  ${"x".repeat(500)}`, cursor: "url(https://example.com), auto" })], stage);
    assert.equal(h.label.length, 80);
    assert.equal(h.cursor, "pointer");
  });
});

describe("velocity", () => {
  it("is in pixels per second, and none after a stop", () => {
    assert.deepEqual(velocity({ x: 0, y: 10, time: 100 }, { x: 8, y: 6, time: 116 }), { vx: 500, vy: -250 });
    assert.deepEqual(velocity(null, { x: 8, y: 6, time: 116 }), { vx: 0, vy: 0 });
    assert.deepEqual(velocity({ x: 0, y: 0, time: 0 }, { x: 8, y: 6, time: 900 }), { vx: 0, vy: 0 });
    assert.deepEqual(velocity({ x: 0, y: 0, time: 5 }, { x: 8, y: 6, time: 5 }), { vx: 0, vy: 0 });
  });
});
