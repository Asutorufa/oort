import assert from "node:assert/strict";
import { test } from "node:test";
import { layout, NODE_H, NODE_W, type Box, type DiagramEdge, type Placed } from "./diagramLayout.ts";

const nodes = (...ids: string[]) => ids.map((id) => ({ id, label: id }));
const edge = (from: string, to: string, label?: string): DiagramEdge => ({ from, to, label });
const overlap = (a: Box, b: Box) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;

/** No line runs through a node, no label covers a node or another label, all of it is in view. */
function clean(p: Placed) {
  const boxes = p.nodes.map((n) => ({ id: n.node.id, x: n.x, y: n.y, w: NODE_W, h: NODE_H }));
  for (const r of p.edges)
    for (const b of boxes)
      assert.ok(!r.samples.some((s) => s.x > b.x + 1 && s.x < b.x + b.w - 1 && s.y > b.y + 1 && s.y < b.y + b.h - 1), `${r.edge.from}→${r.edge.to} crosses ${b.id}`);
  const labels = p.edges.flatMap((r) => (r.label ? [r.label] : []));
  labels.forEach((l, i) => {
    assert.ok(!boxes.some((b) => overlap(l, b)), `label ${l.text} covers a node`);
    assert.ok(!labels.slice(i + 1).some((o) => overlap(l, o)), `label ${l.text} covers a label`);
    assert.ok(l.x >= p.bounds.x && l.y >= p.bounds.y && l.x + l.w <= p.bounds.x + p.bounds.w && l.y + l.h <= p.bounds.y + p.bounds.h, `label ${l.text} is cut off`);
  });
}

test("a feedback edge goes around, top to bottom and left to right", () => {
  const down = layout(nodes("window", "document", "body", "button"), [
    edge("window", "document", "捕获"),
    edge("document", "body"),
    edge("body", "button", "目标阶段"),
    edge("button", "document", "事件冒泡"),
  ]);
  assert.ok(down.vertical);
  clean(down);
  const across = layout(nodes("client", "server", "db"), [edge("client", "server", "JSON payload"), edge("server", "db", "query"), edge("db", "client", "result")]);
  assert.ok(!across.vertical);
  clean(across);
});

test("edges that skip a layer and fan out keep their labels apart", () => {
  clean(
    layout(nodes("a", "b", "c", "d", "e"), [edge("a", "b", "one"), edge("b", "c", "two"), edge("a", "c", "skips over"), edge("b", "d", "three"), edge("b", "e", "four"), edge("e", "a", "back")]),
  );
  clean(layout(nodes("hub", "x", "y", "z"), [edge("hub", "x", "JSON payload"), edge("hub", "y", "JSON payload"), edge("hub", "z", "JSON payload")]));
});

test("long labels widen the gap between layers", () => {
  const gap = (label?: string) => {
    const p = layout(nodes("a", "b"), [edge("a", "b", label)]);
    return p.nodes[1].x - p.nodes[0].x;
  };
  assert.ok(gap("a rather long label") > gap());
});
