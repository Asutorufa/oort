/**
 * Places the nodes of a diagram (the model's grid positions, or layers by edge direction) and
 * routes its edges: labels sit on pills clear of nodes and each other, and edges that would
 * cross a node, or run against the flow, go around the outside through the gaps between layers.
 */

export interface DiagramNode {
  id: string;
  label: string;
  title?: string;
  description?: string;
  specs?: unknown;
  ask?: string;
  x?: number;
  y?: number;
}
export interface DiagramEdge {
  from: string;
  to: string;
  label?: string;
}

export const NODE_W = 132;
export const NODE_H = 44;
export const LABEL_H = 17;
const GAP_ALONG = 56;
const GAP_ACROSS = 22;
/** Wider than this reads better top to bottom. */
const MAX_WIDTH = 820;
const LABEL_CHARS = 18;
const LANE = 14;
const CORNER = 10;

export interface Point {
  x: number;
  y: number;
}
export interface Box extends Point {
  w: number;
  h: number;
}
export interface Route {
  edge: DiagramEdge;
  d: string;
  /** Points along the drawn line. */
  samples: Point[];
  label?: Box & { text: string };
}
export interface Placed {
  nodes: { node: DiagramNode; x: number; y: number }[];
  edges: Route[];
  bounds: Box;
  vertical: boolean;
}

const wide = (ch: string) => (ch.codePointAt(0) ?? 0) > 0x2e7f;
/** Width of a label at the edge font size. */
export const labelWidth = (text: string) => Array.from(text).reduce((w, ch) => w + (wide(ch) ? 11 : 6), 0) + 12;

/** The longest path to each node, ignoring edges that close a cycle. */
function layers(ids: string[], edges: DiagramEdge[]): Map<string, number> {
  const out = new Map<string, string[]>(ids.map((id) => [id, []]));
  for (const e of edges) if (e.from !== e.to && out.has(e.from) && out.has(e.to)) out.get(e.from)!.push(e.to);
  const order: string[] = [];
  const state = new Map<string, "open" | "done">();
  const back = new Set<string>();
  const visit = (id: string) => {
    state.set(id, "open");
    for (const next of out.get(id)!) {
      if (state.get(next) === "open") back.add(`${id}\0${next}`);
      else if (!state.has(next)) visit(next);
    }
    state.set(id, "done");
    order.push(id);
  };
  const targets = new Set(edges.map((e) => e.to));
  for (const id of [...ids.filter((i) => !targets.has(i)), ...ids]) if (!state.has(id)) visit(id);
  const depth = new Map(ids.map((id) => [id, 0]));
  for (const id of order.reverse())
    for (const next of out.get(id)!) if (!back.has(`${id}\0${next}`)) depth.set(next, Math.max(depth.get(next)!, depth.get(id)! + 1));
  return depth;
}

const overlaps = (a: Box, b: Box) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
const inside = (p: Point, b: Box) => p.x > b.x && p.x < b.x + b.w && p.y > b.y && p.y < b.y + b.h;
const boxOf = (p: Point): Box => ({ x: p.x, y: p.y, w: NODE_W, h: NODE_H });

/** A curve between the facing sides of two nodes. */
function curve(a: Point, b: Point): { d: string; samples: Point[] } {
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  const sideways = Math.abs(dx) >= NODE_W;
  const from = sideways
    ? { x: a.x + (dx > 0 ? NODE_W : 0), y: a.y + NODE_H / 2 }
    : { x: a.x + NODE_W / 2, y: a.y + (dy > 0 ? NODE_H : 0) };
  const to = sideways
    ? { x: b.x + (dx > 0 ? 0 : NODE_W), y: b.y + NODE_H / 2 }
    : { x: b.x + NODE_W / 2, y: b.y + (dy > 0 ? 0 : NODE_H) };
  const bend = sideways ? (to.x - from.x) / 2 : (to.y - from.y) / 2;
  const c1 = sideways ? { x: from.x + bend, y: from.y } : { x: from.x, y: from.y + bend };
  const c2 = sideways ? { x: to.x - bend, y: to.y } : { x: to.x, y: to.y - bend };
  const at = (t: number, k: "x" | "y") => (1 - t) ** 3 * from[k] + 3 * (1 - t) ** 2 * t * c1[k] + 3 * (1 - t) * t ** 2 * c2[k] + t ** 3 * to[k];
  return {
    d: `M${from.x},${from.y} C${c1.x},${c1.y} ${c2.x},${c2.y} ${to.x},${to.y}`,
    samples: Array.from({ length: 41 }, (_, i) => ({ x: at(i / 40, "x"), y: at(i / 40, "y") })),
  };
}

/** Right angles with rounded corners, sampled every few units. */
function polyline(points: Point[]): { d: string; samples: Point[] } {
  const pts = points.filter((p, i) => i === 0 || p.x !== points[i - 1].x || p.y !== points[i - 1].y);
  const toward = (a: Point, b: Point, by: number) => {
    const len = Math.hypot(b.x - a.x, b.y - a.y);
    const k = Math.min(by, len / 2) / (len || 1);
    return { x: a.x + (b.x - a.x) * k, y: a.y + (b.y - a.y) * k };
  };
  let d = `M${pts[0].x},${pts[0].y}`;
  for (let i = 1; i < pts.length - 1; i++) {
    const into = toward(pts[i], pts[i - 1], CORNER);
    const out = toward(pts[i], pts[i + 1], CORNER);
    d += ` L${into.x},${into.y} Q${pts[i].x},${pts[i].y} ${out.x},${out.y}`;
  }
  const end = pts[pts.length - 1];
  d += ` L${end.x},${end.y}`;
  const samples: Point[] = [];
  for (let i = 1; i < pts.length; i++) {
    const a = pts[i - 1];
    const b = pts[i];
    const n = Math.max(1, Math.ceil(Math.hypot(b.x - a.x, b.y - a.y) / 6));
    for (let k = 0; k <= n; k++) samples.push({ x: a.x + ((b.x - a.x) * k) / n, y: a.y + ((b.y - a.y) * k) / n });
  }
  return { d, samples };
}

/** The first spot along the line where the pill covers neither a node nor another pill. */
function placeLabel(text: string, samples: Point[], taken: Box[]): Box & { text: string } {
  const w = labelWidth(text);
  const at = (t: number, dy: number) => {
    const p = samples[Math.round(t * (samples.length - 1))];
    return { x: p.x - w / 2, y: p.y - LABEL_H / 2 + dy, w, h: LABEL_H, text };
  };
  const spots = [0.5, 0.62, 0.38, 0.74, 0.26, 0.84, 0.16];
  for (const dy of [0, -LABEL_H, LABEL_H, -2 * LABEL_H, 2 * LABEL_H])
    for (const t of spots) {
      const box = at(t, dy);
      if (!taken.some((other) => overlaps(box, other))) return box;
    }
  return at(0.5, 0);
}

export function layout(nodes: DiagramNode[], edges: DiagramEdge[]): Placed {
  const given = nodes.length > 0 && nodes.every((n) => Number.isFinite(n.x) && Number.isFinite(n.y));
  const label = (e: DiagramEdge) => (e.label ? fit(String(e.label), LABEL_CHARS) : "");
  const widest = Math.max(0, ...edges.map((e) => (label(e) ? labelWidth(label(e)) : 0)));
  let cells: { node: DiagramNode; col: number; row: number }[];
  let vertical = false;
  let gapX = Math.max(GAP_ALONG, widest + 20);
  if (given) {
    const clamp = (v: number) => Math.min(Math.max(v, 0), 12);
    const minX = Math.min(...nodes.map((n) => n.x!));
    const minY = Math.min(...nodes.map((n) => n.y!));
    cells = nodes.map((node) => ({ node, col: clamp(node.x! - minX), row: clamp(node.y! - minY) }));
  } else {
    const depth = layers(nodes.map((n) => n.id), edges);
    const groups: DiagramNode[][] = [];
    for (const n of nodes) (groups[depth.get(n.id)!] ??= []).push(n);
    const filled = groups.filter(Boolean);
    vertical = filled.length * (NODE_W + gapX) > MAX_WIDTH;
    const most = Math.max(1, ...filled.map((g) => g.length));
    cells = filled.flatMap((g, along) =>
      g.map((node, i) => {
        const across = i + (most - g.length) / 2;
        return vertical ? { node, col: across, row: along } : { node, col: along, row: across };
      }),
    );
  }
  // Top to bottom, labels need room beside each other instead of between layers.
  if (vertical) gapX = Math.max(GAP_ACROSS, Math.min(widest, 96));
  const gapY = vertical ? GAP_ALONG : widest ? GAP_ACROSS + LABEL_H : GAP_ACROSS;
  const placed = cells.map((c) => ({ node: c.node, x: c.col * (NODE_W + gapX), y: c.row * (NODE_H + gapY) }));

  const at = new Map(placed.map((p) => [p.node.id, p]));
  const maxRight = Math.max(0, ...placed.map((p) => p.x + NODE_W));
  const maxBottom = Math.max(0, ...placed.map((p) => p.y + NODE_H));
  let lanesAfter = 0;
  let lanesBefore = 0;
  const routes: Route[] = [];
  for (const edge of edges) {
    const a = at.get(edge.from);
    const b = at.get(edge.to);
    if (!a || !b || a === b) continue;
    let line = curve(a, b);
    const blocked = placed.some((p) => p !== a && p !== b && line.samples.some((s) => inside(s, boxOf(p))));
    const against = !given && (vertical ? b.y < a.y : b.x < a.x);
    if (blocked || against) {
      if (vertical) {
        // Down into the gap below `a`, along an outer lane, back through the gap above `b`.
        const left = a.x + b.x + NODE_W < maxRight;
        const lane = left ? -18 - LANE * lanesBefore++ : maxRight + 18 + LANE * lanesAfter++;
        const port = NODE_W * (left ? 0.25 : 0.75);
        const below = a.y + NODE_H + gapY / 2;
        const above = b.y - gapY / 2;
        line = polyline([
          { x: a.x + port, y: a.y + NODE_H },
          { x: a.x + port, y: below },
          { x: lane, y: below },
          { x: lane, y: above },
          { x: b.x + port, y: above },
          { x: b.x + port, y: b.y },
        ]);
      } else {
        const lane = maxBottom + 18 + (widest ? LABEL_H : LANE) * lanesAfter++;
        const after = a.x + NODE_W + gapX / 2;
        const before = b.x - gapX / 2;
        line = polyline([
          { x: a.x + NODE_W, y: a.y + NODE_H * 0.75 },
          { x: after, y: a.y + NODE_H * 0.75 },
          { x: after, y: lane },
          { x: before, y: lane },
          { x: before, y: b.y + NODE_H * 0.75 },
          { x: b.x, y: b.y + NODE_H * 0.75 },
        ]);
      }
    }
    routes.push({ edge, ...line });
  }

  const taken: Box[] = placed.map(boxOf);
  for (const r of routes) {
    const text = label(r.edge);
    if (!text) continue;
    r.label = placeLabel(text, r.samples, taken);
    taken.push(r.label);
  }

  const xs = [...taken.flatMap((b) => [b.x, b.x + b.w]), ...routes.flatMap((r) => r.samples.map((p) => p.x))];
  const ys = [...taken.flatMap((b) => [b.y, b.y + b.h]), ...routes.flatMap((r) => r.samples.map((p) => p.y))];
  const x = Math.min(0, ...xs) - 2;
  const y = Math.min(0, ...ys) - 2;
  return { nodes: placed, edges: routes, bounds: { x, y, w: Math.max(0, ...xs) + 2 - x, h: Math.max(0, ...ys) + 2 - y }, vertical };
}

/** Shortens a label to the node (wide characters count double). */
export function fit(label: string, max = 18): string {
  let used = 0;
  let out = "";
  for (const ch of label) {
    used += (ch.codePointAt(0) ?? 0) > 0x2e7f ? 2 : 1;
    if (used > max) return `${out}…`;
    out += ch;
  }
  return out;
}
