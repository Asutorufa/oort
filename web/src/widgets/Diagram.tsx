import { motion } from "motion/react";
import { useContext, useId, useState, type KeyboardEvent } from "react";
import { QuoteIcon, XIcon } from "../brand/Icons";
import { Collapse } from "../components/ui";
import { useT } from "../i18n";
import { fade } from "../lib/motion";
import { fit, layout, NODE_H, NODE_W, type DiagramEdge, type DiagramNode } from "./diagramLayout";
import { joinCurrency } from "./format";
import type { WidgetProps } from "./protocol";
import { list, str } from "./spec";
import { StaticContext, WidgetCard } from "./WidgetCard";

/** A node-edge graph: selecting a part highlights it and shows its details, all locally. */
export function Diagram({ id, spec, actions, disabled }: WidgetProps) {
  const nodes = list<DiagramNode>(spec.data.nodes, "id", "label");
  const edges = list<DiagramEdge>(spec.data.edges, "from", "to");
  const [selected, setSelected] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const arrow = useId().replace(/[^a-zA-Z0-9]/g, "");
  const t = useT();
  const still = useContext(StaticContext);
  const described = still ? nodes.filter((n) => n.description || list(n.specs).length) : [];

  const placed = layout(nodes, edges);
  const { bounds } = placed;
  const tone = (e: DiagramEdge) => (selected === e.from || selected === e.to ? "on" : selected ? "dim" : "");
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
        <svg viewBox={`${bounds.x} ${bounds.y} ${bounds.w} ${bounds.h}`} // Never enlarged; a wide one shrinks only so far before it scrolls.
          style={{ maxWidth: bounds.w, minWidth: Math.min(bounds.w, 480) }} role="group" aria-label={spec.title}>
          <defs>
            <marker id={arrow} viewBox="0 0 8 8" refX="7" refY="4" markerWidth="8" markerHeight="8" markerUnits="userSpaceOnUse" orient="auto-start-reverse">
              <path d="M0,0 L8,4 L0,8 z" className="diagram-arrow" />
            </marker>
          </defs>
          {placed.edges.map((r, i) => (
            <g key={i} className={`diagram-edge ${tone(r.edge)}`}>
              <path d={r.d} markerEnd={`url(#${arrow})`} />
            </g>
          ))}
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
          {/* Above everything, so no line runs through a label. */}
          {placed.edges.map(
            (r, i) =>
              r.label && (
                <g key={i} className={`diagram-label ${tone(r.edge)}`}>
                  <rect x={r.label.x} y={r.label.y} width={r.label.w} height={r.label.h} rx={r.label.h / 2} />
                  <text x={r.label.x + r.label.w / 2} y={r.label.y + r.label.h / 2} dy="0.35em" textAnchor="middle">
                    {r.label.text}
                  </text>
                </g>
              ),
          )}
        </svg>
      </div>
      {described.map((n) => (
        <div key={n.id} className="diagram-detail">
          <div className="diagram-about">
            <h5>{str(n.title) || n.label}</h5>
            {n.description && <p>{str(n.description)}</p>}
          </div>
          <div className="diagram-side">
            <dl>
              {list<{ label: string; value: unknown }>(n.specs, "label", "value").map((s, i) => (
                <div key={i}>
                  <dt>{s.label}</dt>
                  <dd>{joinCurrency(str(s.value))}</dd>
                </div>
              ))}
            </dl>
          </div>
        </div>
      ))}
      {!node && !still && <p className="diagram-hint">{t("widget.selectPart")}</p>}
      <Collapse open={!!node}>
        {node && (
          // What it is on the left; its figures and actions on the right.
          <motion.div key={node.id} className="diagram-detail" aria-live="polite" initial={{ opacity: 0, y: 4 }} animate={{ opacity: 1, y: 0 }} transition={fade}>
            <div className="diagram-about">
              <h5>{str(node.title) || node.label}</h5>
              {node.description && <p>{str(node.description)}</p>}
            </div>
            <div className="diagram-side">
              <dl>
                {list<{ label: string; value: unknown }>(node.specs, "label", "value").map((s, i) => (
                  <div key={i}>
                    <dt>{s.label}</dt>
                    <dd>{joinCurrency(str(s.value))}</dd>
                  </div>
                ))}
              </dl>
              <button type="button" className="btn small diagram-ask" disabled={disabled || sending} onClick={() => void ask(node)}>
                <QuoteIcon size={12} />
                {sending ? t("widget.sending") : t("widget.askButton")}
              </button>
              <button type="button" className="btn ghost icon diagram-close" aria-label={t("widget.closeDetail")} title={t("widget.closeDetail")} onClick={() => setSelected(null)}>
                <XIcon size={13} />
              </button>
            </div>
          </motion.div>
        )}
      </Collapse>
    </WidgetCard>
  );
}
