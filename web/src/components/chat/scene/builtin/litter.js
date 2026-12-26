/* oxlint-disable no-unused-vars -- Used by the scenes whose script comes after this one. */

/* Light things that tumble down, lie on the composer in a loose heap and fly up when swept:
   petals and leaves. A scene calls `litterOf()` with what its pieces are. */

const STEP = 4;
const MAX_LIFT = 13;
const BROOM = 16;

/** `make()`: what makes a piece one of its kind; `paint(piece)`: draws it at 0, 0. */
let kind = null;
let falling = [];
/** Oldest first; `u` counts from the left end of the composer, `lift` up from it. */
let resting = [];
/** How high the heap is, for every STEP pixels. */
let levels = [];

/** pieces: {make, paint, fall: [min, max], sway, thick, area (stage per falling piece), most, rest} */
function litterOf(pieces) {
  kind = pieces;
}

function newPiece(anywhere) {
  const { stage } = layout;
  return {
    x: rand(-30, stage.w + 30),
    y: anywhere ? rand(-10, stage.h) : rand(-70, -8),
    vx: 0,
    vy: 0,
    fall: rand(...kind.fall),
    sway: rand(0.5, 1) * kind.sway,
    rate: rand(0.7, 1.5),
    phase: rand(0, TAU),
    rot: rand(0, TAU),
    spin: rand(-1.1, 1.1),
    tilt: rand(0, TAU),
    turn: rand(0.8, 2.2),
    ...kind.make(),
  };
}

const column = (u) => clamp(Math.floor(u / STEP), 0, levels.length - 1);
function heap(u) {
  const c = column(u);
  for (let i = Math.max(0, c - 2); i <= Math.min(levels.length - 1, c + 2); i++) levels[i] += kind.thick * (1 - Math.abs(i - c) / 3);
}
function restack() {
  levels = Array(Math.max(1, Math.ceil(layout.dock.w / STEP))).fill(0);
  for (const p of resting) heap(p.u);
}
const levelAt = (x) => Math.min(MAX_LIFT, levels[column(x - layout.dock.x)] || 0);
const topAt = (x) => groundAt(x) - levelAt(x);

function lay(p, x) {
  resting.push({ ...p, u: x - layout.dock.x, lift: levelAt(x) * rand(0.75, 1), flat: rand(0.35, 0.65), fade: 1 });
  heap(x - layout.dock.x);
}

const most = () => Math.round(Math.min(kind.rest, layout.dock.w * 0.34));

function startLitter() {
  always(20260309, () => {
    restack();
    for (let n = Math.round(layout.dock.w * 0.1); n > 0; n--) lay(newPiece(false), layout.dock.x + rand(6, layout.dock.w - 6));
  });
  while (falling.length < forStage(kind.area, 8, kind.most)) falling.push(newPiece(true));
}

function resizeLitter(old) {
  for (const p of resting) p.u *= layout.dock.w / (old.dock.w || 1);
  for (const p of falling) p.x *= layout.stage.w / (old.stage.w || 1);
  restack();
}

function stepLitter(dt) {
  const { stage } = layout;
  const wind = 12 * Math.sin(time * 0.17) + 7 * Math.sin(time * 0.43 + 2);
  const drag = 1 - Math.exp(-2.4 * dt);
  falling = falling.filter((p) => {
    const before = p.y;
    p.vx += (wind + Math.cos(time * p.rate + p.phase) * p.sway - p.vx) * drag;
    p.vy += (p.fall * (1 + 0.35 * Math.sin(time * p.rate * 2 + p.phase)) - p.vy) * drag;
    p.x += p.vx * dt;
    p.y += p.vy * dt;
    p.rot += p.spin * dt * (1 + Math.min(5, Math.abs(p.vx) / 60));
    p.tilt += p.turn * dt;
    if (p.vy > 0 && onDock(p.x)) {
      const top = topAt(p.x);
      // One blown in from the side is behind the composer and falls on.
      if (p.y >= top && before <= top + 5) {
        lay(p, p.x);
        return false;
      }
    }
    return p.y < stage.h + 14 && p.x > -60 && p.x < stage.w + 60;
  });
  if (falling.length < forStage(kind.area, 8, kind.most)) falling.push(newPiece(false));

  // The oldest make room.
  const over = resting.length - most();
  for (let i = 0; i < over; i++) resting[i].fade -= dt / 1.5;
  if (over > 0 && resting[0].fade <= 0) {
    resting = resting.filter((p) => p.fade > 0);
    restack();
  }
}

/** Throws up what lies within `reach` of a point. Returns how many pieces that were. */
function kick(x, y, reach, vx, vy) {
  let n = 0;
  resting = resting.filter((p) => {
    const at = { x: layout.dock.x + p.u, y: groundAt(layout.dock.x + p.u) - p.lift };
    if (Math.hypot(at.x - x, at.y - y) > reach) return true;
    falling.push({ ...p, ...at, y: at.y - 2, vx: vx * rand(0.5, 1.1) + rand(-45, 45), vy: vy * rand(0.5, 1.2) - rand(10, 40) });
    n++;
    return false;
  });
  if (n) restack();
  return n;
}

function sweepLitter(from, to) {
  const steps = Math.max(1, Math.ceil(Math.hypot(to.x - from.x, to.y - from.y) / 10));
  for (let s = 1; s <= steps; s++) {
    kick(from.x + ((to.x - from.x) * s) / steps, from.y + ((to.y - from.y) * s) / steps, BROOM, clamp(to.vx * 0.3, -260, 260), clamp(to.vy * 0.15, -120, 0) - Math.min(120, 40 + Math.abs(to.vx) * 0.1));
  }
  // A hand makes wind.
  for (const p of falling) {
    const near = 1 - Math.hypot(p.x - to.x, p.y - to.y) / 60;
    if (near <= 0) continue;
    p.vx += clamp(to.vx * 0.08, -60, 60) * near;
    p.vy += clamp(to.vy * 0.08, -60, 60) * near;
  }
}

function drawPiece(p, x, y, flat, alpha) {
  g.save();
  g.globalAlpha = alpha;
  g.translate(x, y);
  // Lying flat it is seen from the side.
  if (flat) g.scale(1, flat);
  g.rotate(p.rot);
  if (!flat) g.scale(1, 0.3 + 0.7 * Math.abs(Math.cos(p.tilt)));
  g.scale(p.size, p.size);
  kind.paint(p);
  g.restore();
}
function drawFalling() {
  for (const p of falling) drawPiece(p, p.x, p.y, 0, 0.85);
}
function drawResting() {
  for (const p of resting) {
    const x = layout.dock.x + p.u;
    drawPiece(p, x, groundAt(x) - p.lift - 1, p.flat, Math.max(0, p.fade));
  }
}
