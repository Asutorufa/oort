/* oxlint-disable no-unused-vars -- The scripts of a scene share one page: kit.js, maybe litter.js, and its own. */

/* What all built-in scenes have in common: the canvas, the clock, where the composer is, what
   flies apart, and talking to the app. A scene gives its own part to `scene()`. */

const canvas = document.getElementById("c");
const g = canvas.getContext("2d");
const TAU = Math.PI * 2;
const clamp = (v, a, b) => Math.max(a, Math.min(b, v));

let random = Math.random;
const rand = (a, b) => a + random() * (b - a);
const pick = (list) => list[Math.floor(random() * list.length)];
/** The same numbers every time inside of `make`, so that changing chats does not reshuffle a scene. */
function always(seed, make) {
  let state = seed;
  random = () => (state = (state * 16807) % 2147483647) / 2147483647;
  try {
    return make();
  } finally {
    random = Math.random;
  }
}

/** The last `layout` message; nothing below runs before the first. */
let layout = null;
let dark = false;
let time = 0;
/** The last `pointer` message. */
let hand = null;

/* ----- the composer ----- */
const onDock = (x) => x > layout.dock.x && x < layout.dock.x + layout.dock.w;
/** How far `x` is from the nearer end of the composer. */
const fromEnd = (x) => Math.max(0, Math.min(x - layout.dock.x, layout.dock.x + layout.dock.w - x));
/** The top edge of the composer, which falls off at its rounded corners. */
function groundAt(x) {
  const { dock } = layout;
  const r = Math.min(dock.radius, dock.w / 2);
  const into = Math.min(r, fromEnd(x));
  return dock.y + r - Math.sqrt(Math.max(0, r * r - (r - into) ** 2));
}
/** Whether a mascot of this height has room above the composer. */
const hasRoom = (height) => layout.dock.w >= 280 && layout.dock.y >= height + 30;
/** Where a mascot stands, near the right end. */
const homeX = () => layout.dock.x + layout.dock.w - 58;

/* ----- small round things that fly apart; `color` is "r,g,b" ----- */
let puffs = [];
function puff(x, y, n, { vx = 0, vy = 0, spread = 30, color, r = [0.8, 2.6], life = [0.45, 1] }) {
  for (let i = 0; i < n && puffs.length < 180; i++) {
    puffs.push({ x, y, vx: vx + rand(-spread, spread), vy: vy + rand(-spread, spread * 0.3), r: rand(...r), age: 0, life: rand(...life), color });
  }
}
function stepPuffs(dt) {
  for (const p of puffs) {
    p.age += dt;
    p.vy += 190 * dt;
    p.vx *= 1 - 1.6 * dt;
    p.x += p.vx * dt;
    p.y += p.vy * dt;
  }
  puffs = puffs.filter((p) => p.age < p.life && !(onDock(p.x) && p.y > groundAt(p.x)));
}

/* ----- drawing ----- */
function dot(x, y, r) {
  g.beginPath();
  g.arc(x, y, r, 0, TAU);
  g.fill();
}
function oval(x, y, rx, ry, turn = 0) {
  g.beginPath();
  g.ellipse(x, y, rx, ry, turn, 0, TAU);
}
/** Fills the current path and draws its edge. */
function paint(fill, edge) {
  g.fillStyle = fill;
  g.fill();
  if (!edge) return;
  g.strokeStyle = edge;
  g.lineWidth = 1.1;
  g.lineJoin = "round";
  g.stroke();
}

/** Where the eyes of someone at `x`, `y` go: to the pointer. */
function lookFrom(x, y) {
  if (!hand) return { x: 0, y: 0 };
  const [dx, dy] = [hand.x - x, hand.y - y];
  const far = Math.hypot(dx, dy) || 1;
  return { x: (dx / far) * 1.4, y: (dy / far) * 1.1 };
}

/** Counts down to a blink now and then. */
function blinker() {
  let left = 3;
  return {
    step(dt) {
      left -= dt;
      if (left < -0.12) left = rand(2.5, 6);
    },
    open: () => left > 0,
  };
}

/* ----- the scene ----- */
/**
 * What a scene is made of. All parts may use `layout`, `dark` and `time`.
 * start(): the first layout is there.        resize(old): it changed.
 * step(dt): `dt` seconds passed.             back(): draw what the composer hides.
 * front(): draw what stands on it.           sweep(from, to): the pointer went there.
 * click(id): a hotspot was clicked.          said(kind): `message_sent` or `turn_done`.
 * spot(): the mascot as {id, x, y, w, h, label: {en, ja, ko}}, or null; x is its middle, y its foot.
 */
let parts = null;
function scene(given) {
  parts = given;
  parent.postMessage({ type: "ready" }, "*");
}

let spots = "";
/** Where the scene can be clicked; told only when that changed. */
function tellHotspots() {
  const s = parts.spot();
  const items = s ? [{ id: s.id, x: Math.round(s.x - s.w / 2), y: Math.round(s.y - s.h), w: s.w, h: s.h - 4, cursor: "pointer", label: s.label[layout.lang] || s.label.en }] : [];
  const next = JSON.stringify(items);
  if (next === spots) return;
  spots = next;
  parent.postMessage({ type: "hotspots", items }, "*");
}

function step(dt) {
  time += dt;
  parts.step(dt);
  stepPuffs(dt);
}

function draw() {
  const { stage, dock } = layout;
  g.clearRect(0, 0, stage.w, stage.h);
  // Nothing passes in front of the composer.
  g.save();
  g.beginPath();
  g.rect(0, 0, stage.w, stage.h);
  g.roundRect(dock.x, dock.y, dock.w, dock.h, dock.radius);
  g.clip("evenodd");
  parts.back();
  g.restore();
  parts.front();
  for (const p of puffs) {
    g.fillStyle = `rgba(${p.color},${0.8 * (1 - p.age / p.life)})`;
    dot(p.x, p.y, p.r);
  }
}

let paused = false;
let raf = 0;
let lastTime = 0;
function frame(now) {
  raf = requestAnimationFrame(frame);
  const dt = (now - lastTime) / 1000;
  // Not more than 60 times a second on a faster screen.
  if (dt < 1 / 62) return;
  lastTime = now;
  step(Math.min(dt, 0.05));
  draw();
  tellHotspots();
}
function run() {
  cancelAnimationFrame(raf);
  if (paused || !layout) return;
  lastTime = performance.now();
  raf = requestAnimationFrame(frame);
}

function onLayout(next) {
  const old = layout;
  layout = next;
  dark = next.theme.mode === "dark";
  const { stage } = next;
  const scale = Math.min(2, devicePixelRatio || 1);
  const [w, h] = [Math.round(stage.w * scale), Math.round(stage.h * scale)];
  if (canvas.width !== w || canvas.height !== h) {
    canvas.width = w;
    canvas.height = h;
  }
  g.setTransform(scale, 0, 0, scale, 0, 0);
  if (old) parts.resize(old);
  else parts.start();
  hand = null;
  draw();
  tellHotspots();
  if (!old) run();
}

/** How many things are in the air: by the size of the stage. */
const forStage = (area, least, most) => Math.round(clamp((layout.stage.w * layout.stage.h) / area, least, most));

addEventListener("message", (e) => {
  if (e.source !== parent) return;
  const m = e.data;
  if (m.type === "layout") return onLayout(m);
  if (m.type === "pause") {
    paused = m.paused;
    return run();
  }
  if (!layout) return;
  if (m.type === "pointer") {
    const from = hand;
    hand = m;
    if (from) parts.sweep(from, m);
  } else if (m.type === "hotspot_click") {
    if (m.id === parts.spot()?.id) parts.click(m.id);
  } else if (m.type === "event") {
    parts.said(m.kind);
  }
});
