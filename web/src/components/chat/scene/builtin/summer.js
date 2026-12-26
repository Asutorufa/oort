/* Summer: the composer holds water that ripples under the pointer, with a duck on it. Bubbles rise
   by day and fireflies wander by night; a click on the duck sends up fireworks. */

/* ----- the water: a row of springs, one for every COL pixels ----- */
const COL = 4;
const DEPTH = 11;
let wave = [];
let speed = [];
let owed = 0;

const colAt = (x) => clamp(Math.floor((x - layout.dock.x) / COL), 0, wave.length - 1);
const depthAt = (x) => DEPTH * Math.min(1, Math.sqrt(fromEnd(x) / 24));
function surfaceAt(x) {
  const depth = depthAt(x);
  const calm = 1.1 * Math.sin(x / 38 + time * 1.3) + 0.6 * Math.sin(x / 17 - time * 1.9);
  return groundAt(x) - Math.max(1, depth + ((wave[colAt(x)] || 0) + calm) * (depth / DEPTH));
}

/** Pushes the water at `x`; up when `force` is positive. */
function push(x, force) {
  if (!onDock(x)) return;
  const c = colAt(x);
  for (let k = -3; k <= 3; k++) if (speed[c + k] !== undefined) speed[c + k] += force * (1 - Math.abs(k) / 4);
}

/** Steps of the same length, whatever the screen does: springs are touchy about that. */
function stepWater(dt) {
  owed = Math.min(owed + dt, 0.1);
  for (; owed >= 1 / 60; owed -= 1 / 60) {
    const n = wave.length;
    for (let i = 0; i < n; i++) speed[i] = (speed[i] + ((wave[i - 1] ?? wave[i]) + (wave[i + 1] ?? wave[i]) - 2 * wave[i]) * 0.2 - wave[i] * 0.012) * 0.982;
    for (let i = 0; i < n; i++) wave[i] = clamp(wave[i] + speed[i], -9, 13);
  }
}

const DROP = "96,176,214";
function splash(x, n, vx, up) {
  puff(x, surfaceAt(x) - 2, n, { vx, vy: -up, spread: 45, color: DROP, r: [0.8, 2.2], life: [0.4, 0.8] });
}

function stir(from, to) {
  const steps = Math.max(1, Math.ceil(Math.hypot(to.x - from.x, to.y - from.y) / 8));
  const fast = Math.min(1, Math.hypot(to.vx, to.vy) / 900);
  for (let s = 1; s <= steps; s++) {
    const x = from.x + ((to.x - from.x) * s) / steps;
    const y = from.y + ((to.y - from.y) * s) / steps;
    if (!onDock(x) || y < surfaceAt(x) - 5 || y > groundAt(x) + 8) continue;
    push(x, -(0.25 + 1.1 * fast));
    if (fast > 0.25 && random() < 0.5) splash(x, 2, clamp(to.vx * 0.15, -120, 120), 60 + 70 * fast);
  }
  if (!dark) {
    for (const f of floats) if (Math.hypot(f.x - to.x, f.y - to.y) < f.r + 7) pop(f);
  }
}

/* ----- bubbles by day, fireflies by night ----- */
let floats = [];
function newFloat(anywhere) {
  const { dock, stage } = layout;
  if (dark) return { x: rand(0, stage.w), y: rand(stage.h * 0.15, dock.y), r: rand(1.1, 1.9), vx: 0, vy: 0, phase: rand(0, TAU), rate: rand(0.5, 1.1), way: rand(0, TAU), age: 0 };
  const x = dock.x + rand(20, dock.w - 20);
  return { x, y: anywhere ? rand(dock.y * 0.3, dock.y - 20) : surfaceAt(x), r: rand(2.2, 6), vx: 0, vy: -rand(14, 30), phase: rand(0, TAU), rate: rand(0.8, 1.8), end: rand(0.05, 0.75) * dock.y, age: 0 };
}
function pop(f) {
  if (f.gone) return;
  f.gone = true;
  puff(f.x, f.y, 5, { spread: 40, color: DROP, r: [0.6, 1.2], life: [0.2, 0.4] });
}
function stepFloats(dt) {
  const { stage, dock } = layout;
  for (const f of floats) {
    f.age += dt;
    if (dark) {
      f.way += rand(-2.4, 2.4) * dt;
      f.vx += (Math.cos(f.way) * 16 - f.vx) * dt;
      f.vy += (Math.sin(f.way) * 9 - f.vy) * dt;
      f.x += f.vx * dt;
      f.y = clamp(f.y + f.vy * dt, 10, dock.y - 6);
      if (f.x < -20 || f.x > stage.w + 20) f.gone = true;
    } else {
      f.x += Math.sin(time * f.rate + f.phase) * 9 * dt;
      f.y += f.vy * dt;
      if (f.y < f.end) pop(f);
    }
  }
  floats = floats.filter((f) => !f.gone);
  if (floats.length < wantedFloats() && random() < dt * 1.5) floats.push(newFloat(false));
}
const wantedFloats = () => (dark ? forStage(48000, 6, 20) : forStage(60000, 5, 14));

function drawFloats() {
  for (const f of floats) {
    const shown = Math.min(1, f.age);
    if (dark) {
      const glow = shown * Math.max(0, Math.sin(time * f.rate + f.phase)) ** 2;
      for (const [r, a] of [[6, 0.1], [3, 0.22], [1, 0.95]]) {
        g.fillStyle = `rgba(212,240,128,${a * glow})`;
        dot(f.x, f.y, f.r * r);
      }
    } else {
      oval(f.x, f.y, f.r, f.r);
      g.fillStyle = `rgba(${DROP},${0.12 * shown})`;
      g.fill();
      g.strokeStyle = `rgba(${DROP},${0.65 * shown})`;
      g.lineWidth = 1;
      g.stroke();
      g.fillStyle = `rgba(255,255,255,${0.9 * shown})`;
      dot(f.x - f.r * 0.35, f.y - f.r * 0.35, f.r * 0.2);
    }
  }
}

/* ----- fireworks ----- */
const SPARKS = { light: ["#E4572E", "#E9A100", "#2A9D8F", "#4A7BD0", "#C9528F"], dark: ["#FF8A65", "#FFD54F", "#80E0C8", "#8FB8FF", "#FF9CCB"] };
let rockets = [];
let sparks = [];

function launch(x, size) {
  if (rockets.length >= 4) return;
  const { dock, stage } = layout;
  const top = Math.max(50, dock.y * rand(0.2, 0.45));
  const gravity = 260;
  const start = groundAt(x) - DEPTH;
  const up = Math.sqrt(2 * gravity * Math.max(30, start - top));
  const to = clamp(x + rand(-0.4, 0.1) * dock.w, 60, stage.w - 60);
  rockets.push({ x, y: start, vx: (to - x) / (up / gravity), vy: -up, gravity, size, color: Math.floor(random() * 5) });
  push(x, 3);
  splash(x, 10, 0, 120);
}
function burst(r) {
  const n = Math.round(46 * r.size);
  for (let i = 0; i < n && sparks.length < 260; i++) {
    // Two rings, the inner one in another color.
    const inner = i % 3 === 0;
    const a = (i / n) * TAU + rand(-0.05, 0.05);
    const v = (inner ? 70 : 150) * r.size * rand(0.9, 1.1);
    sparks.push({ x: r.x, y: r.y, vx: Math.cos(a) * v, vy: Math.sin(a) * v, age: 0, life: rand(0.9, 1.5), color: (r.color + (inner ? 1 : 0)) % 5 });
  }
}
function stepFireworks(dt) {
  for (const r of rockets) {
    r.vy += r.gravity * dt;
    r.x += r.vx * dt;
    r.y += r.vy * dt;
    if (r.vy >= -12) {
      r.done = true;
      burst(r);
    }
  }
  rockets = rockets.filter((r) => !r.done);
  for (const s of sparks) {
    s.age += dt;
    s.vx *= 1 - 1.5 * dt;
    s.vy = s.vy * (1 - 1.5 * dt) + 55 * dt;
    s.x += s.vx * dt;
    s.y += s.vy * dt;
  }
  sparks = sparks.filter((s) => s.age < s.life);
}
function drawFireworks() {
  const colors = SPARKS[dark ? "dark" : "light"];
  g.lineCap = "round";
  const streak = (s, long, width, alpha) => {
    g.globalAlpha = alpha;
    g.strokeStyle = colors[s.color];
    g.lineWidth = width;
    g.beginPath();
    g.moveTo(s.x - s.vx * long, s.y - s.vy * long);
    g.lineTo(s.x, s.y);
    g.stroke();
  };
  for (const r of rockets) streak(r, 0.05, 2.4, 0.9);
  for (const s of sparks) streak(s, 0.06, 2, 1 - (s.age / s.life) ** 2);
  g.globalAlpha = 1;
}

/* ----- the duck ----- */
const duck = { dive: 0, flap: 0, eyes: blinker() };
const duckAt = () => ({ x: homeX() + 5 * Math.sin(time * 0.5), y: surfaceAt(homeX()) + 4 });

function drawDuck() {
  const { x, y } = duckAt();
  const [body, edge, wing, beak, eye] = dark ? ["#F4CB52", "#7A5B16", "#E0AF33", "#EC8A3C", "#2A2118"] : ["#FFD657", "#B98A1C", "#F6BE36", "#F08A35", "#3A2D1C"];
  const look = lookFrom(x - 10, y - 24);
  g.save();
  g.translate(x, y);
  g.rotate(clamp((surfaceAt(homeX() + 10) - surfaceAt(homeX() - 10)) / 20, -0.35, 0.35) - (duck.dive > 0 ? 0.9 * Math.sin((duck.dive / 0.7) * Math.PI) : 0));
  g.beginPath();
  g.moveTo(-17, -9);
  g.quadraticCurveTo(-16, 0, 0, 0);
  g.quadraticCurveTo(17, 0, 21, -16);
  g.quadraticCurveTo(12, -11, 4, -14);
  g.quadraticCurveTo(-8, -17, -17, -9);
  g.closePath();
  paint(body, edge);
  const flap = duck.flap > 0 ? Math.sin(duck.flap * 24) * 0.5 : 0;
  oval(4, -7.5, 8, 4.2, -0.15 - flap);
  paint(wing, edge);
  g.beginPath();
  g.moveTo(-17, -22);
  g.lineTo(-25, -19.5);
  g.lineTo(-17, -17.5);
  g.closePath();
  paint(beak, edge);
  oval(-10, -20, 8.6, 8.2);
  paint(body, edge);
  g.fillStyle = eye;
  if (duck.eyes.open()) dot(-12.6 + look.x * 0.6, -21.5 + look.y * 0.6, 1.5);
  else g.fillRect(-14.2, -21.8, 3, 0.9);
  g.restore();
}

function drawWater() {
  const { dock } = layout;
  const right = dock.x + dock.w;
  const line = new Path2D();
  g.beginPath();
  g.moveTo(dock.x, groundAt(dock.x));
  for (let x = dock.x; x <= right; x += COL) {
    const y = surfaceAt(x);
    g.lineTo(x, y);
    line.lineTo(x, y);
  }
  for (let x = right; x >= dock.x; x -= COL) g.lineTo(x, groundAt(x) + 0.5);
  g.closePath();
  const fill = g.createLinearGradient(0, dock.y - DEPTH - 6, 0, dock.y + 4);
  fill.addColorStop(0, dark ? "rgba(92,170,214,.62)" : "rgba(138,208,236,.6)");
  fill.addColorStop(1, dark ? "rgba(36,92,140,.8)" : "rgba(84,166,214,.72)");
  g.fillStyle = fill;
  g.fill();
  g.strokeStyle = dark ? "rgba(196,232,250,.75)" : "rgba(58,140,190,.75)";
  g.lineWidth = 1.3;
  g.lineJoin = "round";
  g.stroke(line);
}

let wasDark = null;
function fillFloats() {
  // What floats by day is not what flies by night.
  if (wasDark !== dark) floats = Array.from({ length: wantedFloats() }, () => newFloat(true));
  wasDark = dark;
}
const columns = () => Math.max(1, Math.ceil(layout.dock.w / COL));

scene({
  start() {
    wave = Array(columns()).fill(0);
    speed = Array(columns()).fill(0);
    fillFloats();
  },
  resize(old) {
    if (columns() !== wave.length) {
      wave = Array(columns()).fill(0);
      speed = Array(columns()).fill(0);
    }
    // The water swashes when the composer moves.
    const moved = clamp((old.dock.y - layout.dock.y) / 30, -2, 2);
    if (moved) for (let i = 0; i < speed.length; i++) speed[i] -= moved * Math.sin((i / speed.length) * Math.PI * 3);
    fillFloats();
  },
  step(dt) {
    const falling = puffs.filter((p) => p.vy > 0 && onDock(p.x));
    stepWater(dt);
    stepFloats(dt);
    stepFireworks(dt);
    for (const p of falling) {
      if (p.y < surfaceAt(p.x)) continue;
      push(p.x, -0.25);
      p.age = p.life;
    }
    for (const name of ["dive", "flap"]) duck[name] = Math.max(0, duck[name] - dt);
    duck.eyes.step(dt);
  },
  back() {
    drawFloats();
    drawFireworks();
  },
  front() {
    if (hasRoom(40)) drawDuck();
    drawWater();
  },
  sweep: stir,
  spot: () => (hasRoom(40) ? { id: "duck", x: homeX(), y: groundAt(homeX()) - DEPTH + 4, w: 54, h: 38, label: { en: "Launch fireworks", ja: "花火を上げる", ko: "불꽃놀이 쏘기" } } : null),
  click() {
    duck.dive = 0.7;
    push(homeX(), -4);
    launch(homeX() - 34, 1);
  },
  said(kind) {
    if (kind === "message_sent") {
      duck.flap = 0.7;
      push(homeX(), 2);
    } else launch(layout.dock.x + layout.dock.w * rand(0.2, 0.7), 0.6);
  },
});
