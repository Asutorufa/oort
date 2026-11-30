import { useId, useState, type KeyboardEvent } from "react";
import { useT } from "../i18n";
import { edgePath, fit, layout, NODE_H, NODE_W, type DiagramEdge, type DiagramNode } from "./diagramLayout";
import type { WidgetProps } from "./protocol";
import { list, str } from "./spec";
import { WidgetCard } from "./WidgetCard";

/** A node-edge graph: selecting a part highlights it and shows its details, all locally. */
export function Diagram({ id, spec, actions, disabled }: WidgetProps) {
  const nodes = list<DiagramNode>(spec.data.nodes, "id", "label");
  const edges = list<DiagramEdge>(spec.data.edges, "from", "to");
  const [selected, setSelected] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const arrow = useId().replace(/[^a-zA-Z0-9]/g, "");
  const t = useT();

  const placed = layout(nodes, edges);
  const at = new Map(placed.nodes.map((p) => [p.node.id, p]));
  const node = nodes.find((n) => n.id === selected);
  const near = new Set(selected ? edges.flatMap((e) => (e.from === selected ? [e.to] : e.to === selected ? [e.from] : [])) : []);
  const toggle = (next: string) => setSelected((s) => (s === next ? null : next));
  const onKey = (e: KeyboardEvent, next: string) => {
    if (e.key !== "Enter" && e.key !== " ") return;
    e.preventDefault();
    toggle(next);
  };

  const ask = async (n: DiagramNode) => {
    setSending(true);
    try {
      await actions.respond(id, "interactive_diagram", {
        action: "ask",
        node_id: n.id,
        label: n.label,
        question: str(n.ask) || t("widget.askPart", { part: n.label }),
      });
    } finally {
      setSending(false);
    }
  };

  return (
    <WidgetCard title={spec.title} kind="diagram">
      <div className="diagram-canvas">
        <svg viewBox={`0 0 ${placed.width} ${placed.height}`} style={{ maxWidth: placed.width }} role="group" aria-label={spec.title}>
          <defs>
            <marker id={arrow} viewBox="0 0 8 8" refX="7" refY="4" markerWidth="8" markerHeight="8" markerUnits="userSpaceOnUse" orient="auto-start-reverse">
              <path d="M0,0 L8,4 L0,8 z" className="diagram-arrow" />
            </marker>
          </defs>
          {edges.map((e, i) => {
            const a = at.get(e.from);
            const b = at.get(e.to);
            if (!a || !b || a === b) return null;
            const { d, mid } = edgePath(a, b);
            const on = selected === e.from || selected === e.to;
            return (
              <g key={i} className={`diagram-edge ${on ? "on" : selected ? "dim" : ""}`}>
                <path d={d} markerEnd={`url(#${arrow})`} />
                {e.label && (
                  <text x={mid.x} y={mid.y - 5} textAnchor="middle">
                    {fit(String(e.label), 14)}
                  </text>
                )}
              </g>
            );
          })}
          {placed.nodes.map(({ node: n, x, y }) => (
            <g
              key={n.id}
              className={`diagram-node ${selected === n.id ? "on" : near.has(n.id) ? "near" : selected ? "dim" : ""}`}
              transform={`translate(${x},${y})`}
              role="button"
              tabIndex={0}
              aria-pressed={selected === n.id}
              aria-label={String(n.label)}
              onClick={() => toggle(n.id)}
              onKeyDown={(e) => onKey(e, n.id)}
            >
              <title>{String(n.label)}</title>
              <rect width={NODE_W} height={NODE_H} rx={10} />
              <text x={NODE_W / 2} y={NODE_H / 2} dy="0.35em" textAnchor="middle">
                {fit(String(n.label))}
              </text>
            </g>
          ))}
        </svg>
      </div>
      {node ? (
        <div className="diagram-detail" aria-live="polite">
          <h5>{str(node.title) || node.label}</h5>
          {node.description && <p>{str(node.description)}</p>}
          <dl>
            {list<{ label: string; value: unknown }>(node.specs, "label", "value").map((s, i) => (
              <div key={i}>
                <dt>{s.label}</dt>
                <dd>{str(s.value)}</dd>
              </div>
            ))}
          </dl>
          <button type="button" className="chip-btn small" disabled={disabled || sending} onClick={() => void ask(node)}>
            {sending ? t("widget.sending") : t("widget.askButton")}
          </button>
        </div>
      ) : (
        <p className="diagram-hint muted">{t("widget.selectPart")}</p>
      )}
    </WidgetCard>
  );
}
