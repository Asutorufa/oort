/** Places the nodes of a diagram: the model's grid positions, or layers by edge direction. */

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
const GAP_ALONG = 56;
const GAP_ACROSS = 22;
/** Wider than this reads better top to bottom. */
const MAX_WIDTH = 760;

export interface Placed {
  nodes: { node: DiagramNode; x: number; y: number }[];
  width: number;
  height: number;
  vertical: boolean;
}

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

export function layout(nodes: DiagramNode[], edges: DiagramEdge[]): Placed {
  const given = nodes.length > 0 && nodes.every((n) => Number.isFinite(n.x) && Number.isFinite(n.y));
  let cells: { node: DiagramNode; col: number; row: number }[];
  let vertical = false;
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
    vertical = filled.length * (NODE_W + GAP_ALONG) > MAX_WIDTH;
    const widest = Math.max(1, ...filled.map((g) => g.length));
    cells = filled.flatMap((g, along) =>
      g.map((node, i) => {
        const across = i + (widest - g.length) / 2;
        return vertical ? { node, col: across, row: along } : { node, col: along, row: across };
      }),
    );
  }
  const stepX = NODE_W + (vertical ? GAP_ACROSS : GAP_ALONG);
  const stepY = NODE_H + (vertical ? GAP_ALONG - 12 : GAP_ACROSS);
  const placed = cells.map((c) => ({ node: c.node, x: c.col * stepX + 2, y: c.row * stepY + 2 }));
  return {
    nodes: placed,
    width: Math.max(0, ...placed.map((p) => p.x)) + NODE_W + 2,
    height: Math.max(0, ...placed.map((p) => p.y)) + NODE_H + 2,
    vertical,
  };
}

/** A curve between the facing sides of two nodes, and where its label goes. */
export function edgePath(a: { x: number; y: number }, b: { x: number; y: number }): { d: string; mid: { x: number; y: number } } {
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
  return {
    d: `M${from.x},${from.y} C${c1.x},${c1.y} ${c2.x},${c2.y} ${to.x},${to.y}`,
    mid: { x: (from.x + to.x) / 2, y: (from.y + to.y) / 2 },
  };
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
