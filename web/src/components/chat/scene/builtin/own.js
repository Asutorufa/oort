/* The scene every bot has of its own: the bot lives on the composer, with its avatar for a face.
   `layout.bot.seed` decides what floats around it and how, so no two need look alike. */

const SHAPES = ["heart", "star", "ring", "note", "leaf", "spark", "bubble", "petal"];
/* Which way things float, in pixels per second. */
const WAYS = [[0, -13], [0, 12], [11, -4], [-10, 3]];
const HEIGHT = 58;
const FACE = 19;
const HOP = 0.55;
const WAVE = 1.6;
const STROLL = 2.4;
/* A turn whose end nobody told of. */
const THINK_AT_MOST = 180;

const who = () => layout.bot || { name: "", face: "?", seed: 1 };
const shape = () => SHAPES[who().seed % SHAPES.length];
const way = () => WAYS[Math.floor(who().seed / SHAPES.length) % WAYS.length];

const me = { at: 1, from: 1, to: 1, stroll: 0, rest: 12, hop: 0, wave: 0, think: 0 };
/** Its place on the composer: 0 is near the left end, 1 where a mascot stands. */
function myPlace() {
  const left = layout.dock.x + 58;
  const x = left + (homeX() - left) * me.at;
  return { x, y: groundAt(x) };
}

let floaters = [];
function newFloater(anywhere) {
  const { stage } = layout;
  const [vx, vy] = way();
  const f = { x: rand(0, stage.w), y: rand(0, stage.h), vx: 0, vy: 0, size: rand(4.5, 9), turn: rand(-0.5, 0.5), phase: rand(0, TAU), pace: rand(0.7, 1.3), alpha: rand(0.2, 0.42) };
  if (anywhere) return f;
  if (Math.abs(vx) > Math.abs(vy)) f.x = vx > 0 ? -14 : stage.w + 14;
  else f.y = vy > 0 ? -14 : stage.h + 14;
  return f;
}
function fill() {
  const n = forStage(48000, 6, 20);
  always(who().seed % 9973 + 1, () => {
    while (floaters.length < n) floaters.push(newFloater(true));
  });
  floaters.length = n;
}

/** What the bot throws up; the shapes of its scene. */
let bits = [];
function cheer(n) {
  const at = myPlace();
  for (let i = 0; i < n && bits.length < 60; i++) bits.push({ x: at.x + rand(-10, 10), y: at.y - 44, vx: rand(-95, 95), vy: rand(-190, -80), size: rand(4, 8), turn: rand(0, TAU), age: 0, life: rand(0.9, 1.5) });
}

/** The outline of a shape around 0, 0. */
function trace(kind, s) {
  g.beginPath();
  if (kind === "heart") {
    g.moveTo(0, s * 0.9);
    g.bezierCurveTo(-s * 1.5, -s * 0.2, -s * 0.7, -s * 1.2, 0, -s * 0.4);
    g.bezierCurveTo(s * 0.7, -s * 1.2, s * 1.5, -s * 0.2, 0, s * 0.9);
  } else if (kind === "star" || kind === "spark") {
    const [points, waist] = kind === "star" ? [5, 0.45] : [4, 0.28];
    for (let i = 0; i < points * 2; i++) {
      const [a, r] = [(i / (points * 2)) * TAU - TAU / 4, i % 2 ? s * waist : s];
      if (i) g.lineTo(Math.cos(a) * r, Math.sin(a) * r);
      else g.moveTo(Math.cos(a) * r, Math.sin(a) * r);
    }
    g.closePath();
  } else if (kind === "note") {
    g.ellipse(-s * 0.35, s * 0.7, s * 0.5, s * 0.38, -0.35, 0, TAU);
    g.rect(0, -s, s * 0.17, s * 1.7);
    g.rect(0, -s, s * 0.7, s * 0.3);
  } else if (kind === "leaf" || kind === "petal") {
    const w = kind === "leaf" ? s * 0.62 : s * 0.9;
    g.moveTo(0, -s);
    g.quadraticCurveTo(w, 0, 0, s);
    g.quadraticCurveTo(-w, 0, 0, -s);
  } else {
    g.arc(0, 0, s * 0.8, 0, TAU);
  }
}
function drawShape(x, y, s, turn, alpha) {
  const kind = shape();
  g.save();
  g.translate(x, y);
  g.rotate(turn);
  g.globalAlpha = alpha;
  g.fillStyle = g.strokeStyle = layout.theme.accent;
  g.lineWidth = 1.4;
  trace(kind, s);
  if (kind === "ring" || kind === "bubble") g.stroke();
  else g.fill();
  if (kind === "bubble") dot(-s * 0.28, -s * 0.3, s * 0.15);
  g.restore();
}

function drawThought(x, y) {
  const { accent, bgElevated } = layout.theme;
  g.beginPath();
  g.roundRect(x - 17, y - 9, 34, 18, 9);
  paint(bgElevated, accent);
  g.fillStyle = accent;
  for (const i of [-1, 0, 1]) dot(x + i * 8, y - Math.max(0, Math.sin(time * 5 - i * 0.9 - 1)) * 3 + 1, 2);
}

function drawMe() {
  const at = myPlace();
  const { accent, bgElevated } = layout.theme;
  const { face, image } = who();
  const walking = me.stroll > 0;
  const side = Math.sign(me.to - me.from) || 1;
  const swing = walking ? Math.sin(time * 11) : 0;
  const breath = Math.sin(time * 1.9) * 0.6;
  const up = me.hop > 0 ? Math.sin((1 - me.hop / HOP) * Math.PI) * 13 : Math.abs(swing) * 1.6;
  const look = lookFrom(at.x, at.y - 32);
  g.save();
  g.translate(at.x, at.y - up);

  g.fillStyle = accent;
  for (const s of [-1, 1]) {
    oval(s * 7.5 + (walking ? s * swing * 3 : 0), -3 - (walking ? Math.max(0, s * swing) * 3 : 0), 5.2, 3.4);
    g.fill();
  }
  // The left hand rests, the right one waves.
  const wave = me.wave > 0 ? 1 : 0;
  dot(-FACE - 2.5, -19 + breath + swing * 2, 4);
  dot(FACE + 2.5 + wave * 3, -19 + breath - swing * 2 - wave * (15 + 5 * Math.sin(time * 14)), 4);

  g.translate(0, -26 + breath);
  g.rotate(walking ? side * 0.08 : look.x * 0.06);
  oval(0, 0, FACE, FACE);
  paint(bgElevated);
  if (image) {
    g.save();
    oval(0, 0, FACE, FACE);
    g.clip();
    g.drawImage(image, -FACE, -FACE, FACE * 2, FACE * 2);
    g.restore();
  } else {
    g.fillStyle = accent;
    g.font = '600 21px system-ui, "Apple Color Emoji", "Segoe UI Emoji", "Noto Color Emoji", sans-serif';
    g.textAlign = "center";
    g.textBaseline = "middle";
    g.fillText(face, look.x, 1.5 + look.y);
  }
  g.strokeStyle = accent;
  g.lineWidth = 2.4;
  oval(0, 0, FACE, FACE);
  g.stroke();
  g.restore();
  if (me.think > 0) drawThought(at.x - 34, at.y - 54);
}

scene({
  start: fill,
  resize(old) {
    for (const f of floaters) {
      f.x *= layout.stage.w / (old.stage.w || 1);
      f.y *= layout.stage.h / (old.stage.h || 1);
    }
    fill();
  },
  step(dt) {
    const { stage } = layout;
    const [vx, vy] = way();
    floaters = floaters.map((f) => {
      f.vx *= 1 - 1.8 * dt;
      f.vy *= 1 - 1.8 * dt;
      f.x += (vx * f.pace + Math.sin(time * 0.8 + f.phase) * 7 + f.vx) * dt;
      f.y += (vy * f.pace + Math.cos(time * 0.6 + f.phase) * 4 + f.vy) * dt;
      return f.x < -20 || f.x > stage.w + 20 || f.y < -20 || f.y > stage.h + 20 ? newFloater(false) : f;
    });
    for (const b of bits) {
      b.age += dt;
      b.vy += 260 * dt;
      b.x += b.vx * dt;
      b.y += b.vy * dt;
      b.turn += b.vx * 0.03 * dt;
    }
    bits = bits.filter((b) => b.age < b.life);
    for (const name of ["hop", "wave", "think"]) me[name] = Math.max(0, me[name] - dt);
    if (me.stroll > 0) {
      me.stroll = Math.max(0, me.stroll - dt);
      const done = 1 - me.stroll / STROLL;
      me.at = me.from + (me.to - me.from) * done * done * (3 - 2 * done);
    } else if (me.think === 0 && (me.rest -= dt) < 0) {
      // Not far, and at home most of the time: the end of the composer is the quiet one.
      me.rest = rand(14, 30);
      me.from = me.at;
      me.to = me.at < 1 ? 1 : rand(0.72, 0.9);
      me.stroll = STROLL;
    }
  },
  back() {
    for (const f of floaters) drawShape(f.x, f.y, f.size, f.turn + Math.sin(time * 0.7 + f.phase) * 0.35, f.alpha);
  },
  front() {
    if (hasRoom(HEIGHT)) drawMe();
    for (const b of bits) drawShape(b.x, b.y, b.size, b.turn, 0.9 * (1 - b.age / b.life));
  },
  sweep(from, to) {
    for (const f of floaters) {
      const far = Math.hypot(f.x - to.x, f.y - to.y);
      if (far > 70) continue;
      const push = 1 - far / 70;
      f.vx = clamp(f.vx + to.vx * 0.12 * push, -160, 160);
      f.vy = clamp(f.vy + to.vy * 0.12 * push, -160, 160);
    }
  },
  // Not while it walks: the app would move a button with every step.
  spot: () => (hasRoom(HEIGHT) && me.stroll === 0 ? { id: "bot", ...myPlace(), w: 48, h: HEIGHT, label: { en: "Say hello", ja: "あいさつする", ko: "인사하기" } } : null),
  click() {
    me.hop = HOP;
    me.wave = WAVE;
    cheer(14);
  },
  said(kind) {
    if (kind === "message_sent") {
      me.hop = HOP;
      me.think = THINK_AT_MOST;
    } else {
      me.think = 0;
      me.wave = WAVE;
      cheer(6);
    }
  },
});
