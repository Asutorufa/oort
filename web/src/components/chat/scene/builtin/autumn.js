/* Autumn: leaves heap up on the composer, and a hedgehog rolls through them. */

const LEAVES = { light: ["#D9622B", "#E58A2E", "#C2412D", "#E9B23A", "#A8632F"], dark: ["#D2693A", "#DC8E42", "#B94E3C", "#DBB04B", "#9C6A41"] };
/** Each about one unit across, the stalk down. */
const SHAPES = [
  // Maple
  new Path2D("M0 .32L-.2 .36-.16 .22-.44 .26-.36 .12-.58-.04-.4-.08-.46-.32-.24-.22-.2-.34-.1-.26 0-.62 .1-.26 .2-.34 .24-.22 .46-.32 .4-.08 .58-.04 .36 .12 .44 .26 .16 .22 .2 .36Z"),
  // Ginkgo
  new Path2D("M0 .34C-.2 .1-.5 .02-.62-.1C-.52-.42-.22-.54-.04-.5L0-.32 .04-.5C.22-.54 .52-.42 .62-.1C.5 .02 .2 .1 0 .34Z"),
  // Beech
  new Path2D("M0 .42C-.4 .2-.38-.3 0-.6C.38-.3 .4 .2 0 .42Z"),
];
const STALK = new Path2D("M0 .62L0-.2");

litterOf({
  make: () => {
    const shape = pick([0, 0, 1, 2]);
    return { shape, size: rand(12, 17), shade: shape === 1 ? 3 : pick([0, 1, 2, 4]) };
  },
  paint(p) {
    const color = LEAVES[dark ? "dark" : "light"][p.shade];
    g.fillStyle = color;
    g.fill(SHAPES[p.shape]);
    g.strokeStyle = dark ? "rgba(40,22,12,.45)" : "rgba(96,48,20,.4)";
    g.lineWidth = 0.06;
    g.stroke(STALK);
  },
  fall: [28, 52],
  sway: 34,
  thick: 1.5,
  area: 42000,
  most: 24,
  rest: 190,
});

/* ----- the hedgehog ----- */
const ROLL = 3.4;
const hog = { roll: 0, hop: 0, sniff: 0, far: 0, x: 0, turn: 0, eyes: blinker() };
const hogHome = () => homeX() + 2;
const hogY = () => groundAt(hogHome());

function rollOut() {
  if (hog.roll > 0) return;
  hog.roll = ROLL;
  hog.x = hogHome();
  hog.far = Math.min(layout.dock.w * rand(0.45, 0.75), 460);
}

/** There and back again, through the leaves. */
function stepRoll(dt) {
  if (hog.roll <= 0) return;
  hog.roll = Math.max(0, hog.roll - dt);
  const x = hogHome() - hog.far * Math.sin((1 - hog.roll / ROLL) * Math.PI);
  const moved = x - hog.x;
  hog.x = x;
  hog.turn += moved / 12;
  const speed = moved / dt;
  if (Math.abs(speed) > 60) kick(x + Math.sign(moved) * 8, groundAt(x) - 5, 17, speed * 0.4, -110);
}

function spikes(cx, cy, inner, outer, from, to, n) {
  g.beginPath();
  for (let i = 0; i <= n * 2; i++) {
    const a = from + ((to - from) * i) / (n * 2);
    const r = i % 2 ? outer : inner;
    g.lineTo(cx + Math.cos(a) * r, cy + Math.sin(a) * r);
  }
  g.closePath();
}

function drawHog() {
  const [back, edge, tips, face, nose] = dark ? ["#8E6B50", "#4A3527", "#C9A580", "#EBD3B5", "#2A1F1A"] : ["#80604A", "#553E2F", "#B79473", "#F3DDC0", "#33251D"];
  g.save();
  if (hog.roll > 0) {
    g.translate(hog.x, groundAt(hog.x) - 13);
    g.rotate(hog.turn);
    spikes(0, 0, 10.5, 14, 0, TAU, 15);
    paint(back, edge);
    g.strokeStyle = tips;
    g.lineWidth = 1.3;
    g.beginPath();
    for (let i = 0; i < 9; i++) {
      const a = (i / 9) * TAU;
      g.moveTo(Math.cos(a) * 4, Math.sin(a) * 4);
      g.lineTo(Math.cos(a) * 8, Math.sin(a) * 8);
    }
    g.stroke();
    return g.restore();
  }
  const look = lookFrom(hogHome() - 12, hogY() - 10);
  g.translate(hogHome(), hogY() - (hog.hop > 0 ? Math.abs(Math.sin((hog.hop / 0.6) * TAU)) * 6 : 0));
  g.fillStyle = edge;
  for (const x of [-9, -3, 7, 12]) {
    oval(x, -1.4, 3, 1.7);
    g.fill();
  }
  // The face, with a nose that is never quite still.
  const sniff = (hog.sniff > 0 ? 1.4 : 0.35) * Math.sin(time * (hog.sniff > 0 ? 22 : 5));
  g.beginPath();
  g.moveTo(-6, -20);
  g.quadraticCurveTo(-17, -17, -24, -8 + sniff);
  g.quadraticCurveTo(-23, -2, -8, -2);
  g.closePath();
  paint(face, edge);
  g.fillStyle = nose;
  dot(-23.6, -8 + sniff, 2.1);
  if (hog.eyes.open()) dot(-14.5 + look.x * 0.6, -11 + look.y * 0.6, 1.5);
  else g.fillRect(-16, -11.3, 3, 0.9);

  spikes(4, -3, 17, 21.5, -Math.PI * 0.86, 0.02, 11);
  paint(back, edge);
  g.strokeStyle = tips;
  g.lineWidth = 1.3;
  g.lineCap = "round";
  g.beginPath();
  for (const [r, n, off] of [[8, 4, 0.2], [13, 6, 0]]) {
    for (let i = 0; i < n; i++) {
      const a = -Math.PI * 0.8 + ((i + 0.5 + off) / n) * Math.PI * 0.72;
      g.moveTo(4 + Math.cos(a) * r, -3 + Math.sin(a) * r);
      g.lineTo(4 + Math.cos(a) * (r + 3.4), -3 + Math.sin(a) * (r + 3.4));
    }
  }
  g.stroke();
  oval(-6.5, -17, 2.8, 3.2, -0.4);
  paint(face, edge);
  g.restore();
}

scene({
  start: startLitter,
  resize: resizeLitter,
  step(dt) {
    stepLitter(dt);
    stepRoll(dt);
    for (const name of ["hop", "sniff"]) hog[name] = Math.max(0, hog[name] - dt);
    hog.eyes.step(dt);
  },
  back: drawFalling,
  front() {
    if (hasRoom(34)) drawHog();
    drawResting();
  },
  sweep: sweepLitter,
  // Not while it is on its way.
  spot: () => (hasRoom(34) && hog.roll <= 0 ? { id: "hedgehog", x: hogHome(), y: hogY(), w: 54, h: 34, label: { en: "Let the hedgehog roll", ja: "ハリネズミを転がす", ko: "고슴도치 굴리기" } } : null),
  click: rollOut,
  said(kind) {
    if (kind === "message_sent") hog.hop = 0.6;
    else hog.sniff = 1.6;
  },
});
