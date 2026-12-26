/* Spring: cherry petals drift onto the composer, where a cat naps. */

const PINKS = { light: ["#F7B9CC", "#F9CAD8", "#F2A1BB", "#FBD9E3"], dark: ["#E9A5BB", "#F0BACB", "#D98DA8", "#F6D0DC"] };
/** One petal, about one unit across, with its notch. */
const PETAL = new Path2D("M0 .6C-.55 .3-.62-.25-.22-.6L0-.42 .22-.6C.62-.25 .55 .3 0 .6Z");

litterOf({
  make: () => ({ size: rand(7, 11), shade: Math.floor(random() * 4) }),
  paint(p) {
    g.fillStyle = PINKS[dark ? "dark" : "light"][p.shade];
    g.fill(PETAL);
  },
  fall: [20, 38],
  sway: 26,
  thick: 1,
  area: 26000,
  most: 38,
  rest: 260,
});

/* ----- the cat ----- */
const cat = { awake: 0, jump: 0, wag: 0, eyes: blinker() };
let hearts = [];
const catAt = () => ({ x: homeX() - 4, y: groundAt(homeX()) });

function pet() {
  const { x, y } = catAt();
  cat.awake = 5;
  cat.jump = 0.5;
  kick(x, y, 80, 0, -150);
  // A few of its own, in case it was swept before.
  for (let i = 0; i < 9; i++) falling.push({ ...newPiece(false), x: x + rand(-24, 24), y: y - rand(8, 24), vx: rand(-150, 150), vy: rand(-230, -110) });
  if (hearts.length < 6) hearts.push({ x: x - 16, y: y - 36, age: 0 });
}

function drawHeart(h) {
  g.save();
  g.globalAlpha = Math.min(1, 2 * (1 - h.age / 1.6));
  g.translate(h.x + 4 * Math.sin(h.age * 4), h.y - h.age * 26);
  g.beginPath();
  g.moveTo(0, 4.5);
  g.bezierCurveTo(-9, -2, -4, -8, 0, -3);
  g.bezierCurveTo(4, -8, 9, -2, 0, 4.5);
  paint(dark ? "#F08CAA" : "#EE6F94");
  g.restore();
}

function drawCat() {
  const { x, y } = catAt();
  const [fur, edge, ginger, grey, pink] = dark ? ["#F1EBE4", "#77695F", "#E0954F", "#6B625E", "#E79AA8"] : ["#FFFDFA", "#8D7C71", "#EFA45E", "#6A5F5B", "#F0A3B0"];
  const awake = cat.awake > 0;
  const up = awake ? 4 : 0;
  const breath = 1 + 0.025 * Math.sin(time * 1.7);
  g.save();
  g.translate(x, y - (cat.jump > 0 ? Math.sin((cat.jump / 0.5) * Math.PI) * 14 : 0));

  // The tail lies around it, or wags.
  const wag = cat.wag > 0 ? Math.sin(cat.wag * 9) * 7 : 0;
  g.lineCap = "round";
  for (const [width, color] of [[7.4, edge], [5.2, ginger]]) {
    g.strokeStyle = color;
    g.lineWidth = width;
    g.beginPath();
    g.moveTo(20, -7);
    if (awake || cat.wag > 0) g.quadraticCurveTo(34, -8, 31 + wag, -25);
    else g.quadraticCurveTo(33, -3, 12, -3.5);
    g.stroke();
  }

  g.save();
  g.scale(1, breath);
  oval(4, -11.5, 21, 11.5);
  paint(fur, edge);
  g.clip();
  oval(14, -21, 11, 8, 0.4);
  paint(ginger);
  oval(-1, -23, 6, 4.5);
  paint(grey);
  g.restore();
  oval(-9, -2.6, 5, 2.6);
  paint(fur, edge);

  // The head rests on the paws while it sleeps.
  const look = awake ? lookFrom(x - 16, y - 20) : { x: 0, y: 0 };
  g.translate(-16 + look.x * 0.6, -13.5 - up);
  const twitch = !awake && Math.sin(time * 0.9) > 0.985 ? 1.5 : 0;
  for (const side of [-1, 1]) {
    g.beginPath();
    g.moveTo(side * 9, -3);
    g.lineTo(side * 8.4 + twitch * side, -14);
    g.lineTo(side * 1.6, -8.5);
    g.closePath();
    paint(side < 0 ? grey : ginger, edge);
  }
  oval(0, 0, 10.8, 9);
  paint(fur, edge);
  g.fillStyle = pink;
  dot(0, 2, 1.1);
  g.fillStyle = grey;
  g.strokeStyle = grey;
  g.lineWidth = 1.1;
  for (const side of [-4.2, 4.2]) {
    if (awake && cat.eyes.open()) dot(side + look.x, -0.8 + look.y, 1.5);
    else {
      g.beginPath();
      g.arc(side, -1.2, 1.9, 0.15 * Math.PI, 0.85 * Math.PI);
      g.stroke();
    }
  }
  g.lineWidth = 0.7;
  g.beginPath();
  for (const side of [-1, 1]) {
    g.moveTo(0, 3);
    g.quadraticCurveTo(side * 1.4, 5, side * 2.8, 3.8);
    g.moveTo(side * 6.5, 2.2);
    g.lineTo(side * 13, 1.2);
    g.moveTo(side * 6.5, 3.6);
    g.lineTo(side * 12.6, 4.4);
  }
  g.stroke();
  g.restore();
}

scene({
  start: startLitter,
  resize: resizeLitter,
  step(dt) {
    stepLitter(dt);
    for (const name of ["awake", "jump", "wag"]) cat[name] = Math.max(0, cat[name] - dt);
    cat.eyes.step(dt);
    for (const h of hearts) h.age += dt;
    hearts = hearts.filter((h) => h.age < 1.6);
  },
  back: drawFalling,
  front() {
    if (hasRoom(40)) drawCat();
    drawResting();
    for (const h of hearts) drawHeart(h);
  },
  sweep: sweepLitter,
  spot: () => (hasRoom(40) ? { id: "cat", ...catAt(), w: 62, h: 40, label: { en: "Pet the cat", ja: "猫をなでる", ko: "고양이 쓰다듬기" } } : null),
  click: pet,
  said(kind) {
    if (kind === "message_sent") cat.awake = Math.max(cat.awake, 2);
    else cat.wag = 2;
  },
});
