import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createContext, runInContext } from "node:vm";
import { checkHotspots } from "./bridge.ts";
import { scenePage } from "./page.ts";
import { SCENES } from "./scenes.ts";

const source = (name: string) => readFileSync(new URL(`./builtin/${name}.js`, import.meta.url), "utf8");
/** `examples/plugins/oort-rainy-day` has to keep the same promises. */
const EXAMPLE = "rain";
const example = () => readFileSync(new URL("../../../../../examples/plugins/oort-rainy-day/scenes/rain.html", import.meta.url), "utf8");
const page = (name: string) => name === EXAMPLE ? example() : scenePage(...["kit", ...(name === "spring" || name === "autumn" ? ["litter"] : []), name].map(source));
const SEED = 309;
const NAMES = ["spring", "summer", "autumn", "winter", "own"];

const layout = (over: object = {}) => ({
  type: "layout",
  stage: { w: 1000, h: 600 },
  dock: { x: 120, y: 480, w: 760, h: 100, radius: 16 },
  theme: { mode: "light", accent: "#2F6B52", bgCanvas: "#fff", bgElevated: "#fff" },
  lang: "en",
  ...over,
});
const stage = { w: 1000, h: 600 };

/** A scene in a page without a screen; `seconds` lets its clock run. Drawing with a bad number fails. */
function open(name: string) {
  const check = (what: string, args: unknown[]) => {
    for (const a of args) if (typeof a === "number") assert.ok(Number.isFinite(a), `${name}: ${what}(${args.join(", ")})`);
  };
  const drawing = () => new Proxy({}, { get: (_, what) => (...args: unknown[]) => (check(String(what), args), String(what).startsWith("create") ? drawing() : undefined), set: () => true });
  const noop = () => {};
  const posted: { type: string; items?: { id: string; label: string; x: number }[] }[] = [];
  let onMessage: (e: object) => void = noop;
  let next: ((now: number) => void) | null = null;
  let now = 0;
  const context = drawing();
  const parent = { postMessage: (m: object) => posted.push(JSON.parse(JSON.stringify(m))) };
  const world = createContext({
    document: { getElementById: () => ({ getContext: () => context, width: 0, height: 0 }) },
    Path2D: class { lineTo(...a: number[]) { check("lineTo", a); } moveTo(...a: number[]) { check("moveTo", a); } },
    devicePixelRatio: 2,
    performance: { now: () => now },
    requestAnimationFrame: (f: (now: number) => void) => ((next = f), 1),
    cancelAnimationFrame: () => (next = null),
    addEventListener: (_: string, f: (e: object) => void) => (onMessage = f),
    parent,
  });
  // Always the same petals: a test must not depend on luck.
  runInContext(`{ let seed = ${SEED}; Math.random = () => (seed = (seed * 48271) % 2147483647) / 2147483647; }`, world);
  runInContext(/<script>([\s\S]*)<\/script>/.exec(page(name))![1], world);
  const read = <V>(code: string) => runInContext(code, world) as V;
  const tell = (data: object, from: object = parent) => onMessage({ source: from, data });
  return {
    posted,
    read,
    tell,
    spots: () => posted.findLast((m) => m.type === "hotspots")?.items ?? [],
    running: () => next !== null,
    pointer: (x: number, y: number, vx = 0) => tell({ type: "pointer", x, y, vx, vy: 0, down: false }),
    /** On the mascot, if it can be clicked now. */
    click: () => {
      const spot = posted.findLast((m) => m.type === "hotspots")?.items?.[0];
      if (spot) tell({ type: "hotspot_click", id: spot.id, x: 0, y: 0 });
    },
    /** Long times: the same steps, drawn once at the end. */
    rush: (s: number) => void read(`for (let i = 0; i < ${s * 30}; i++) step(1 / 30); draw(); tellHotspots()`),
    seconds(s: number) {
      for (const end = now + s * 1000; now < end && next; ) {
        now += 20;
        (next as (now: number) => void)(now);
      }
    },
  };
}

for (const name of NAMES) {
  describe(`${name}, like every built-in scene`, () => {
    it("says it is ready, and listens to the app only", () => {
      const s = open(name);
      assert.deepEqual(s.posted.map((m) => m.type), ["ready"]);
      s.tell({ type: "pointer", x: 1, y: 1, vx: 0, vy: 0, down: false });
      s.tell({ type: "event", kind: "turn_done" });
      s.tell(layout(), {});
      assert.equal(s.running(), false);
      s.tell(layout());
      assert.equal(s.running(), true);
    });

    it("stops while paused", () => {
      const s = open(name);
      s.tell(layout());
      s.tell({ type: "pause", paused: true });
      s.tell(layout());
      assert.equal(s.running(), false);
      s.tell({ type: "pause", paused: false });
      assert.equal(s.running(), true);
    });

    it("has one mascot that the app accepts, in the language of the app", () => {
      const labels = ["en", "ja", "ko", "xx"].map((lang) => {
        const s = open(name);
        s.tell(layout({ lang }));
        const [spot] = checkHotspots(s.spots(), stage);
        assert.ok(spot.y + spot.h <= 482, "above the composer");
        assert.ok(spot.x > 120 && spot.x + spot.w < 880 && spot.w >= 40 && spot.h >= 28);
        return spot.label;
      });
      assert.equal(new Set(labels).size, 3);
      assert.equal(labels[3], labels[0], "English when it does not know the language");
    });

    it("has no mascot where there is no room", () => {
      const s = open(name);
      s.tell(layout({ dock: { x: 10, y: 480, w: 240, h: 100, radius: 14 } }));
      assert.deepEqual(s.spots(), []);
      s.tell({ type: "hotspot_click", id: "snowman", x: 0, y: 0 });
      s.seconds(1);
    });

    it("lives through a long, busy time in both modes without growing", () => {
      const s = open(name);
      s.tell(layout());
      for (let i = 0; i < 41; i++) {
        s.click();
        s.tell({ type: "event", kind: i % 2 ? "message_sent" : "turn_done" });
        for (let k = 0; k < 4; k++) s.pointer(100 + ((i * 97 + k * 230) % 800), 470 + ((i * 7) % 16), i % 2 ? 900 : -900);
        if (i % 7 === 0) s.tell(layout({ dock: { x: 120, y: 480 - (i % 3) * 60, w: 760 - (i % 5) * 90, h: 100, radius: 16 } }));
        if (i % 20 === 0) s.tell(layout({ theme: { mode: i % 40 ? "dark" : "light", accent: "#000", bgCanvas: "#000", bgElevated: "#000" } }));
        s.seconds(0.1);
        s.rush(1.4);
      }
      const lists = { spring: "falling.length + resting.length + hearts.length", autumn: "falling.length + resting.length", summer: "floats.length + rockets.length + sparks.length", winter: "flakes.length + balls.length", own: "floaters.length + bits.length" }[name]!;
      assert.ok(s.read<number>(`${lists} + puffs.length`) < 700, String(s.read(lists)));
    });

    it("looks the same at the start of every chat", () => {
      const first = { spring: "resting", autumn: "resting", summer: "wave", winter: "bank", own: "floaters" }[name]!;
      const [a, b] = [open(name), open(name)].map((s) => (s.tell(layout()), s.read<string>(`JSON.stringify(${first})`)));
      assert.equal(a, b);
    });

    it("allows itself no network and declares no color scheme", () => {
      assert.match(page(name), /http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'"/);
      assert.doesNotMatch(page(name), /https?:\/\/|color-scheme/);
    });
  });
}

describe("a bot's own scene", () => {
  const bot = (seed: number, over: object = {}) => layout({ bot: { name: "Mia", face: "🌿", seed, ...over } });

  it("differs from bot to bot", () => {
    const looks = Array.from({ length: 32 }, (_, seed) => {
      const s = open("own");
      s.tell(bot(seed));
      return s.read<string>("shape() + way()");
    });
    assert.equal(new Set(looks).size, 32);
  });

  it("draws every shape, a picture for a face, and itself walking", () => {
    for (let seed = 0; seed < 8; seed++) {
      const s = open("own");
      s.tell(bot(seed, seed % 2 ? { image: {} } : {}));
      s.click();
      s.seconds(0.4);
      s.rush(16);
      assert.ok(s.read<boolean>("me.at < 1 || me.rest < 14"), "it went for a walk");
    }
  });

  it("thinks from a message to the end of the turn, then waves", () => {
    const s = open("own");
    s.tell(bot(3));
    s.tell({ type: "event", kind: "message_sent" });
    s.seconds(3);
    assert.ok(s.read<boolean>("me.think > 0 && me.wave === 0"));
    s.tell({ type: "event", kind: "turn_done" });
    assert.ok(s.read<boolean>("me.think === 0 && me.wave > 0 && bits.length === 6"));
  });

  it("offers no button while it walks", () => {
    const s = open("own");
    s.tell(bot(3));
    assert.equal(s.spots().length, 1);
    s.seconds(12.5);
    assert.ok(s.read<boolean>("me.stroll > 0"));
    assert.equal(s.spots().length, 0);
    s.seconds(3);
    assert.equal(s.spots().length, 1);
  });
});

describe("the example of a plugin's scene", () => {
  it("rains on the composer until the frog stops it, with room for the frog", () => {
    const s = open(EXAMPLE);
    assert.deepEqual(s.posted, [{ type: "ready" }]);
    s.tell(layout(), {});
    assert.equal(s.running(), false, "listens to the app only");
    s.tell(layout({ lang: "ja" }));
    assert.deepEqual(checkHotspots(s.spots(), stage).map((h) => h.label), ["雨を止める"]);
    s.seconds(2);
    assert.ok(s.read<boolean>("drops.length > 20 && rings.length > 0"));
    s.pointer(300, 478, 800);
    s.click();
    s.seconds(4);
    assert.equal(s.read("drops.length"), 0);
    s.seconds(11);
    assert.ok(s.read<boolean>("drops.length > 20 && splashes.length <= 204 && rings.length <= 81"));
    s.tell({ type: "pause", paused: true });
    assert.equal(s.running(), false);
    s.tell(layout({ dock: { x: 10, y: 480, w: 200, h: 100, radius: 14 } }));
    assert.deepEqual(s.spots(), []);
  });

  it("needs no network and leaves the chat visible", () => {
    assert.doesNotMatch(example().replace(/<!--.*?-->/gs, ""), /https?:|\bsrc=|color-scheme/);
  });
});

it("covers every scene", () => assert.deepEqual([...SCENES.map((s) => s.id.split("-")[0]), "own"], NAMES));

for (const name of ["spring", "autumn"]) {
  describe(`${name}: petals and leaves`, () => {
    it("heap up on the composer, up to a limit", () => {
      const s = open(name);
      s.tell(layout());
      const start = s.read<number>("resting.length");
      s.rush(60);
      assert.ok(s.read<number>("resting.length") > start, `${start}`);
      s.rush(900);
      assert.ok(s.read<boolean>("resting.length <= most() + 40"));
      assert.ok(s.read<boolean>("resting.every((p) => p.lift >= 0 && p.lift <= MAX_LIFT && p.u >= 0 && p.u <= layout.dock.w)"));
    });

    it("fly up where the pointer goes, and only there", () => {
      const s = open(name);
      s.tell(layout());
      s.rush(90);
      const lying = (from: number, to: number) => s.read<number>(`resting.filter((p) => p.u > ${from} && p.u < ${to}).length`);
      const [near, far, air] = [lying(140, 220), lying(400, 700), s.read<number>("falling.length")];
      assert.ok(near > 0);
      s.pointer(250, 474);
      s.pointer(350, 474, 900);
      assert.equal(lying(140, 220), 0);
      assert.equal(lying(400, 700), far);
      assert.ok(s.read<number>("falling.length") > air);
      // On its way down it may still touch some.
      s.pointer(350, 540);
      const all = s.read<number>("resting.length");
      s.pointer(700, 540, 900);
      assert.equal(s.read<number>("resting.length"), all, "not from on the composer");
    });
  });
}

describe("spring", () => {
  it("wakes the cat with a pat, for a while", () => {
    const s = open("spring");
    s.tell(layout());
    s.click();
    assert.ok(s.read<boolean>("cat.awake > 0 && hearts.length === 1"));
    s.seconds(6);
    assert.ok(s.read<boolean>("cat.awake === 0 && hearts.length === 0"));
  });
});

describe("autumn", () => {
  it("rolls the hedgehog out and home again, through the leaves", () => {
    const s = open("autumn");
    s.tell(layout());
    s.rush(60);
    const home = s.spots()[0].x;
    const lying = s.read<number>("resting.length");
    s.click();
    s.seconds(1.7);
    assert.ok(s.read<number>("hogHome() - hog.x") > 200);
    assert.deepEqual(s.spots(), [], "cannot be clicked on its way");
    assert.ok(s.read<number>("resting.length") < lying);
    s.seconds(2.5);
    assert.equal(s.spots()[0].x, home);
  });
});

describe("summer", () => {
  const swell = "wave.reduce((a, h) => a + Math.abs(h), 0)";
  it("ripples where the pointer goes, and calms down", () => {
    const s = open("summer");
    s.tell(layout());
    s.seconds(1);
    assert.equal(s.read<number>(swell), 0);
    s.pointer(300, 474);
    s.pointer(400, 474, 900);
    s.seconds(0.2);
    const stirred = s.read<number>(swell);
    assert.ok(stirred > 5, String(stirred));
    s.rush(25);
    assert.ok(s.read<number>(swell) < stirred * 0.1);
  });

  it("sends up fireworks from the duck, and small ones after an answer", () => {
    const s = open("summer");
    s.tell(layout());
    s.click();
    assert.equal(s.read("rockets.length"), 1);
    for (let i = 0; i < 100 && !s.read<number>("sparks.length"); i++) s.seconds(0.02);
    const big = s.read<number>("sparks.length");
    assert.ok(s.read<boolean>("sparks.every((p) => p.y > 0 && p.y < 400)"));
    s.seconds(4);
    assert.equal(s.read("rockets.length + sparks.length"), 0);
    s.tell({ type: "event", kind: "turn_done" });
    for (let i = 0; i < 100 && !s.read<number>("sparks.length"); i++) s.seconds(0.02);
    assert.ok(s.read<number>("sparks.length") < big);
  });

  it("has bubbles by day and fireflies by night", () => {
    const s = open("summer");
    s.tell(layout());
    assert.ok(s.read<boolean>("floats.length > 0 && floats.every((f) => f.end > 0)"));
    s.tell(layout({ theme: { mode: "dark", accent: "#000", bgCanvas: "#000", bgElevated: "#000" } }));
    assert.ok(s.read<boolean>("floats.length > 0 && floats.every((f) => f.end === undefined)"));
  });
});

describe("winter", () => {
  const snow = (s: ReturnType<typeof open>) => s.read<number>("bank.reduce((a, b) => a + b, 0) * COL");

  it("piles snow on the composer, up to a limit", () => {
    const s = open("winter");
    s.tell(layout());
    const start = snow(s);
    s.rush(60);
    assert.ok(snow(s) > start * 1.3, `${start} → ${snow(s)}`);
    s.rush(1200);
    assert.ok(s.read<boolean>("bank.every((h) => h >= 0 && h <= 20.01)"));
  });

  it("is swept away where the pointer goes, and only there", () => {
    const s = open("winter");
    s.tell(layout());
    s.rush(60);
    const at = (x: number) => s.read<number>(`bank[colAt(${x})]`);
    const [near, far, before] = [at(300), at(700), snow(s)];
    s.pointer(250, 474);
    s.pointer(350, 474, 900);
    assert.ok(at(300) < near * 0.3, `${near} → ${at(300)}`);
    assert.equal(at(700), far);
    assert.ok(snow(s) < before && s.read<number>("puffs.length") > 0);
    const swept = snow(s);
    for (const y of [200, 540]) {
      s.tell(layout());
      for (const x of [200, 800, 200]) s.pointer(x, y, 900);
    }
    assert.equal(snow(s), swept, "not from above or on the composer");
  });

  it("throws a snowball that lands on the composer", () => {
    const s = open("winter");
    s.tell(layout());
    s.tell({ type: "hotspot_click", id: "other", x: 0, y: 0 });
    assert.equal(s.read("balls.length"), 0);
    s.click();
    s.seconds(0.2);
    assert.ok(s.read<number>("balls[0].y") < 450, "it flies");
    s.seconds(3);
    assert.equal(s.read("balls.length"), 0);
  });

  it("keeps its snow when the composer grows or gets narrower", () => {
    const s = open("winter");
    s.tell(layout());
    s.rush(30);
    const mean = () => s.read<number>("bank.reduce((a, b) => a + b, 0) / bank.length");
    const before = mean();
    s.tell(layout({ dock: { x: 120, y: 400, w: 760, h: 180, radius: 16 } }));
    assert.equal(mean(), before);
    s.tell(layout({ dock: { x: 60, y: 400, w: 500, h: 180, radius: 16 } }));
    assert.ok(Math.abs(mean() - before) < before * 0.1);
  });
});
