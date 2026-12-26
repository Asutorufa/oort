/* Winter: snow that settles on the composer, and a snowman who throws snowballs. */

/* White snow does not show on a white page: in light mode it has the blue of its shadows. */
const PALETTE = {
  light: { flake: "138,168,204", bank: ["#FFFFFF", "#DCE7F3"], edge: "rgba(128,158,194,.75)", ball: ["#FFFFFF", "#D3E0EE"], coal: "#2B2F36", hat: "#2B2F36", twig: "#8A6A4F" },
  dark: { flake: "222,233,246", bank: ["#E9F0F8", "#A9B9CB"], edge: "rgba(255,255,255,.35)", ball: ["#F3F7FB", "#A7B6C8"], coal: "#1B1E24", hat: "#4A5261", twig: "#A5825F" },
};
const colors = () => (dark ? PALETTE.dark : PALETTE.light);

/* ----- the snow on the composer: one height for every COL pixels ----- */
const COL = 3;
const MAX_HEIGHT = 20;
/** What one flake adds, in square pixels. */
const FLAKE_AREA = 26;
let bank = [];

const colAt = (x) => clamp(Math.floor((x - layout.dock.x) / COL), 0, bank.length - 1);
/** Snow slides off towards the ends. */
const limitAt = (i) => MAX_HEIGHT * Math.min(1, Math.sqrt((Math.min(i, bank.length - 1 - i) * COL) / 60));
const surfaceAt = (x) => groundAt(x) - (bank[colAt(x)] || 0);

/** A thin, uneven layer that is always the same. */
function firstSnow(n) {
  bank = Array(n).fill(0);
  bank = bank.map((_, i) => {
    const x = i * COL;
    return Math.min(3.2 + 1.6 * Math.sin(x / 47) + 1.1 * Math.sin(x / 19 + 2) + 0.5 * Math.sin(x / 7), limitAt(i));
  });
}

const SPREAD = [0.04, 0.09, 0.15, 0.2, 0.2, 0.15, 0.1, 0.07];
function addSnow(x, area) {
  const c = Math.floor((x - layout.dock.x) / COL);
  SPREAD.forEach((share, k) => {
    const i = c + k - 4;
    if (i < 0 || i >= bank.length) return;
    bank[i] = Math.min(Math.max(bank[i], limitAt(i)), bank[i] + (area * share) / COL);
  });
}

/** Steep sides slip until they rest, and the wind rounds off what sticks out. */
function settle() {
  const steepest = 1.1;
  for (let pass = 0; pass < 2; pass++) {
    for (let i = 0; i < bank.length - 1; i++) {
      const d = bank[i] - bank[i + 1];
      const move = d * 0.004 + Math.max(0, Math.abs(d) - steepest) * 0.25 * Math.sign(d);
      bank[i] -= move;
      bank[i + 1] += move;
    }
  }
}

/* ----- what flies ----- */
let flakes = [];
let balls = [];

function newFlake(anywhere) {
  const depth = random();
  return {
    x: rand(-20, layout.stage.w + 20),
    y: anywhere ? rand(-10, layout.stage.h) : rand(-30, -4),
    r: 0.9 + depth * 1.9,
    fall: 22 + depth * 38,
    sway: rand(6, 18),
    rate: rand(0.4, 1.1),
    phase: rand(0, TAU),
    alpha: 0.3 + depth * 0.5,
  };
}
function fillAir() {
  const wanted = forStage(9000, 24, 120);
  while (flakes.length < wanted) flakes.push(newFlake(true));
  flakes.length = wanted;
}

/* ----- the pointer as a broom ----- */
const BROOM = 13;
function sweepSnow(from, to) {
  const steps = Math.max(1, Math.ceil(Math.hypot(to.x - from.x, to.y - from.y) / 6));
  const reach = Math.ceil(BROOM / COL);
  for (let s = 1; s <= steps; s++) {
    const x = from.x + ((to.x - from.x) * s) / steps;
    const y = from.y + ((to.y - from.y) * s) / steps;
    if (!onDock(x) || y < surfaceAt(x) - BROOM || y > groundAt(x) + BROOM * 0.6) continue;
    const c = colAt(x);
    let taken = 0;
    for (let i = Math.max(0, c - reach); i <= Math.min(bank.length - 1, c + reach); i++) {
      const take = bank[i] * Math.min(1, (1 - Math.abs(i - c) / (reach + 1)) * 1.3);
      bank[i] -= take;
      taken += take * COL;
    }
    // Some of it is pushed ahead, the rest flies up.
    if (taken > 1 && Math.abs(to.vx) > 40) addSnow(x + Math.sign(to.vx) * (BROOM + 6), taken * 0.35);
    if (taken > 2) puff(x, surfaceAt(x) - 1, Math.min(5, 1 + taken / 14), { vx: clamp(to.vx * 0.22, -160, 160), vy: -38 - Math.min(60, Math.abs(to.vx) * 0.05), spread: 34, color: colors().flake });
  }
}

/* ----- the snowman ----- */
const man = { hop: 0, wave: 0, toss: 0, eyes: blinker() };
const manAt = () => {
  const x = homeX();
  return { x, y: groundAt(x) - Math.min(6, bank[colAt(x)] || 0) * 0.5 };
};

function throwBall() {
  if (balls.length >= 6) return;
  const from = manAt();
  man.toss = 0.45;
  const [x, y] = [from.x - 17, from.y - 40];
  const to = layout.dock.x + layout.dock.w * rand(0.06, 0.55);
  const gravity = 620;
  const rise = Math.max(20, Math.min(rand(110, 230), y - 20));
  const up = Math.sqrt(2 * gravity * rise);
  // Up to the top and down again to where it lands.
  const flight = up / gravity + Math.sqrt((2 * (rise + groundAt(to) - y)) / gravity);
  balls.push({ x, y, vx: (to - x) / flight, vy: -up, gravity });
}

function stepBalls(dt) {
  const color = colors().flake;
  for (const b of balls) {
    b.vy += b.gravity * dt;
    b.x += b.vx * dt;
    b.y += b.vy * dt;
    if (random() < 0.5) puff(b.x, b.y, 1, { vx: b.vx * 0.15, spread: 8, color });
    if (b.vy > 0 && b.y >= surfaceAt(b.x) - 2) {
      b.done = true;
      puff(b.x, b.y, 22, { vx: b.vx * 0.12, vy: -80, spread: 95, color });
      for (const off of [-9, -3, 3, 9]) addSnow(b.x + off, 34);
    }
  }
  balls = balls.filter((b) => !b.done && b.y < layout.stage.h + 20);
}

/* ----- drawing ----- */
function drawBank() {
  const { dock } = layout;
  const right = dock.x + dock.w;
  const outline = new Path2D();
  g.beginPath();
  g.moveTo(dock.x, groundAt(dock.x));
  for (let i = 0; i < bank.length; i++) {
    const x = Math.min(right, dock.x + (i + 0.5) * COL);
    const y = groundAt(x) - bank[i];
    g.lineTo(x, y);
    if (bank[i] > 0.6) outline.lineTo(x, y);
    else outline.moveTo(x, groundAt(x));
  }
  for (let x = right; x >= dock.x; x -= COL) g.lineTo(x, groundAt(x) + 0.5);
  g.closePath();
  const { bank: shades, edge } = colors();
  const fill = g.createLinearGradient(0, dock.y - MAX_HEIGHT, 0, dock.y + 4);
  fill.addColorStop(0, shades[0]);
  fill.addColorStop(1, shades[1]);
  g.fillStyle = fill;
  g.fill();
  g.strokeStyle = edge;
  g.lineWidth = 1;
  g.lineJoin = "round";
  g.stroke(outline);
}

function ballOfSnow(x, y, r) {
  const { ball, edge } = colors();
  const fill = g.createRadialGradient(x - r * 0.35, y - r * 0.4, r * 0.2, x, y, r * 1.1);
  fill.addColorStop(0, ball[0]);
  fill.addColorStop(1, ball[1]);
  oval(x, y, r, r);
  paint(fill, edge);
}

function twig(x1, y1, x2, y2) {
  const [dx, dy] = [x2 - x1, y2 - y1];
  g.beginPath();
  g.moveTo(x1, y1);
  g.lineTo(x2, y2);
  g.moveTo(x1 + dx * 0.68, y1 + dy * 0.68);
  g.lineTo(x1 + dx * 0.9 - dy * 0.22, y1 + dy * 0.9 + dx * 0.22);
  g.stroke();
}

function box(x, y, w, h, r) {
  g.beginPath();
  g.roundRect(x, y, w, h, r);
  g.fill();
}

function drawMan() {
  const at = manAt();
  const { coal, hat, twig: wood } = colors();
  const look = lookFrom(at.x, at.y - 46);
  g.save();
  g.translate(at.x, at.y - (man.hop > 0 ? Math.abs(Math.sin((man.hop / 0.7) * TAU)) * 7 : 0));
  g.strokeStyle = wood;
  g.lineWidth = 2;
  g.lineCap = "round";
  // The arm on the left throws, the one on the right waves.
  const toss = man.toss > 0 ? Math.sin((man.toss / 0.45) * Math.PI) : 0;
  twig(-11, -25, -21 + toss * 4, -30 - toss * 15);
  twig(11, -25, 21, -30 - (man.wave > 0 ? 9 + 5 * Math.sin(man.wave * 16) : 0));

  ballOfSnow(0, -12, 14);
  ballOfSnow(0, -28, 11);
  g.fillStyle = coal;
  dot(0, -26, 1.2);
  dot(0, -21, 1.2);
  ballOfSnow(0, -44, 9);

  // The scarf has the accent color of the app.
  g.fillStyle = layout.theme.accent;
  box(-8.5, -38.5, 17, 4.5, 2.2);
  box(3, -36, 4.5, 11, 1.8);

  g.fillStyle = coal;
  for (const side of [-3.2, 3.2]) {
    if (man.eyes.open()) dot(side + look.x, -46 + look.y, 1.3);
    else g.fillRect(side - 1.4 + look.x, -46.3 + look.y, 2.8, 0.9);
  }
  g.fillStyle = "#E8833A";
  g.beginPath();
  g.moveTo(look.x, -44.6 + look.y);
  g.lineTo(-7 + look.x * 1.5, -42.6 + look.y);
  g.lineTo(look.x, -41.8 + look.y);
  g.closePath();
  g.fill();

  g.fillStyle = hat;
  box(-8.5, -53.5, 17, 2.4, 1.2);
  box(-5.5, -61, 11, 8.5, 1.5);
  g.fillStyle = layout.theme.accent;
  g.fillRect(-5.5, -55.6, 11, 2);
  g.restore();
}

scene({
  start() {
    firstSnow(Math.max(1, Math.ceil(layout.dock.w / COL)));
    fillAir();
  },
  resize(old) {
    // The same snow on a wider or narrower composer.
    const n = Math.max(1, Math.ceil(layout.dock.w / COL));
    if (n !== bank.length) bank = Array.from({ length: n }, (_, i) => bank[Math.floor((i / n) * bank.length)]);
    for (const f of flakes) f.x *= layout.stage.w / (old.stage.w || 1);
    fillAir();
  },
  step(dt) {
    const { stage } = layout;
    const wind = 7 * Math.sin(time * 0.13) + 4 * Math.sin(time * 0.37 + 1);
    flakes = flakes.map((f) => {
      const before = f.y;
      f.y += f.fall * dt;
      f.x += (wind + Math.cos(time * f.rate + f.phase) * f.sway) * dt;
      const top = onDock(f.x) ? surfaceAt(f.x) : Infinity;
      if (f.y < top) return f.y > stage.h + 6 || f.x < -40 || f.x > stage.w + 40 ? newFlake(false) : f;
      // One blown in from the side is behind the composer and is not seen again.
      if (before <= top + 4) addSnow(f.x, FLAKE_AREA);
      return newFlake(false);
    });
    settle();
    stepBalls(dt);
    for (const name of ["hop", "wave", "toss"]) man[name] = Math.max(0, man[name] - dt);
    man.eyes.step(dt);
  },
  back() {
    const { flake } = colors();
    for (const f of flakes) {
      // A soft edge, for less than a gradient costs.
      g.fillStyle = `rgba(${flake},${f.alpha * 0.4})`;
      dot(f.x, f.y, f.r * 1.35);
      g.fillStyle = `rgba(${flake},${f.alpha})`;
      dot(f.x, f.y, f.r * 0.8);
    }
  },
  front() {
    drawBank();
    if (hasRoom(62)) drawMan();
    for (const b of balls) ballOfSnow(b.x, b.y, 5);
  },
  sweep: sweepSnow,
  spot: () => (hasRoom(62) ? { id: "snowman", ...manAt(), w: 46, h: 62, label: { en: "Throw a snowball", ja: "雪玉を投げる", ko: "눈덩이 던지기" } } : null),
  click: throwBall,
  said(kind) {
    if (kind === "message_sent") man.hop = 0.7;
    else man.wave = 1.4;
  },
});
