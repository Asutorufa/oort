import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createContext, runInContext } from "node:vm";
import { checkHotspots } from "./bridge.ts";

const html = readFileSync(new URL("./winter-snow.html", import.meta.url), "utf8");
const script = /<script>([\s\S]*)<\/script>/.exec(html)![1];

const layout = (over: object = {}) => ({
  type: "layout",
  stage: { w: 1000, h: 600 },
  dock: { x: 120, y: 480, w: 760, h: 100, radius: 16 },
  theme: { mode: "light", accent: "#2F6B52", bgCanvas: "#fff", bgElevated: "#fff" },
  lang: "en",
  ...over,
});

/** The scene in a page without a screen; `seconds` lets its clock run. */
function scene() {
  const noop = () => {};
  const context = new Proxy({}, { get: (_, name) => (String(name).startsWith("create") ? () => ({ addColorStop: noop }) : noop), set: () => true });
  const posted: { type: string; items?: unknown[] }[] = [];
  let onMessage: (e: object) => void = noop;
  let next: ((now: number) => void) | null = null;
  let now = 0;
  const parent = { postMessage: (m: { type: string }) => posted.push(JSON.parse(JSON.stringify(m))) };
  const world = createContext({
    document: { getElementById: () => ({ getContext: () => context, width: 0, height: 0 }) },
    Path2D: class { lineTo() {} moveTo() {} },
    devicePixelRatio: 2,
    performance: { now: () => now },
    requestAnimationFrame: (f: (now: number) => void) => ((next = f), 1),
    cancelAnimationFrame: () => (next = null),
    addEventListener: (_: string, f: (e: object) => void) => (onMessage = f),
    parent,
  });
  runInContext(script, world);
  return {
    posted,
    tell: (data: object, source: object = parent) => onMessage({ source, data }),
    running: () => next !== null,
    seconds(s: number) {
      for (const end = now + s * 1000; now < end && next; ) {
        now += 20;
        const f = next as (now: number) => void;
        f(now);
      }
    },
    read: <V>(code: string) => runInContext(code, world) as V,
    snow: () => runInContext("bank.reduce((a, b) => a + b, 0) * COL", world) as number,
  };
}

describe("winter snow", () => {
  it("says it is ready and waits for the layout", () => {
    const s = scene();
    assert.deepEqual(s.posted.map((m) => m.type), ["ready"]);
    assert.equal(s.running(), false);
    s.tell(layout(), {});
    assert.equal(s.running(), false, "only the app is listened to");
    s.tell(layout());
    assert.equal(s.running(), true);
  });

  it("piles up on the composer, up to a limit", () => {
    const s = scene();
    s.tell(layout());
    const start = s.snow();
    s.seconds(60);
    assert.ok(s.snow() > start * 1.3, `${start} → ${s.snow()}`);
    s.seconds(1200);
    assert.ok(s.read<number>("Math.max(...bank)") <= 20.01);
    assert.ok(s.read<boolean>("bank.every((h) => h >= 0)"));
    assert.ok(s.read<number>("flakes.length + puffs.length") <= 300);
  });

  it("is swept away where the pointer goes, and only there", () => {
    const s = scene();
    s.tell(layout());
    s.seconds(60);
    const at = (x: number) => s.read<number>(`bank[colAt(${x})]`);
    const [near, far] = [at(300), at(700)];
    const before = s.snow();
    s.tell({ type: "pointer", x: 250, y: 474, vx: 0, vy: 0, down: false });
    s.tell({ type: "pointer", x: 350, y: 474, vx: 900, vy: 0, down: false });
    assert.ok(at(300) < near * 0.3, `${near} → ${at(300)}`);
    assert.equal(at(700), far);
    assert.ok(s.snow() < before);
    assert.ok(s.read<number>("puffs.length") > 0);
  });

  it("is left alone by a pointer above it or on the composer", () => {
    const s = scene();
    s.tell(layout());
    const before = s.snow();
    for (const y of [200, 530]) for (const x of [200, 800]) s.tell({ type: "pointer", x, y, vx: 900, vy: 0, down: false });
    // The way from one to the other crosses the snow; the moves along each do not.
    const moved = s.snow();
    s.tell(layout());
    for (const x of [200, 800, 200]) s.tell({ type: "pointer", x, y: 530, vx: 900, vy: 0, down: false });
    assert.equal(s.snow(), moved);
    assert.ok(moved <= before);
  });

  it("throws a snowball that lands on the composer", () => {
    const s = scene();
    s.tell(layout());
    const spots = checkHotspots(s.posted.at(-1)?.items, { w: 1000, h: 600 });
    assert.deepEqual(spots.map((h) => [h.id, h.label]), [["snowman", "Throw a snowball"]]);
    assert.ok(spots[0].y + spots[0].h <= 480, "above the composer");
    s.tell({ type: "hotspot_click", id: "other", x: 0, y: 0 });
    assert.equal(s.read("balls.length"), 0);
    s.tell({ type: "hotspot_click", id: "snowman", x: 0, y: 0 });
    assert.equal(s.read("balls.length"), 1);
    s.seconds(0.2);
    assert.ok(s.read<number>("balls[0].y") < 450, "it flies");
    s.seconds(3);
    assert.equal(s.read("balls.length"), 0);
  });

  it("speaks the language of the app and has no snowman where there is no room", () => {
    const s = scene();
    s.tell(layout({ lang: "ja" }));
    assert.equal(checkHotspots(s.posted.at(-1)?.items, { w: 1000, h: 600 })[0].label, "雪玉を投げる");
    s.tell(layout({ dock: { x: 10, y: 480, w: 240, h: 100, radius: 14 } }));
    assert.deepEqual(s.posted.at(-1)?.items, []);
  });

  it("keeps its snow when the composer grows or gets narrower", () => {
    const s = scene();
    s.tell(layout());
    s.seconds(30);
    const mean = () => s.read<number>("bank.reduce((a, b) => a + b, 0) / bank.length");
    const before = mean();
    s.tell(layout({ dock: { x: 120, y: 400, w: 760, h: 180, radius: 16 } }));
    assert.equal(mean(), before);
    s.tell(layout({ dock: { x: 60, y: 400, w: 500, h: 180, radius: 16 } }));
    assert.ok(Math.abs(mean() - before) < before * 0.1);
    s.seconds(1);
  });

  it("stops while paused", () => {
    const s = scene();
    s.tell(layout());
    s.tell({ type: "pause", paused: true });
    assert.equal(s.running(), false);
    s.tell(layout());
    assert.equal(s.running(), false, "a new layout does not wake it");
    s.tell({ type: "pause", paused: false });
    assert.equal(s.running(), true);
  });

  it("allows itself no network", () => {
    assert.match(html, /http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'"/);
    assert.doesNotMatch(html, /https?:\/\/|color-scheme:/);
  });
});
