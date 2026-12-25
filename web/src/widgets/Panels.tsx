/** `columns`, `tabs` and `accordion`: the same panels, disclosed three ways. */
import { motion, useReducedMotion, type Variants } from "motion/react";
import { useContext, useId, useState, type KeyboardEvent } from "react";
import { ChevronDown } from "../brand/Icons";
import { collapse, fade, instantCollapse, spring } from "../lib/motion";
import { Blocks } from "./Blocks";
import { fillTemplate } from "./format";
import type { WidgetProps } from "./protocol";
import { Controls, useScope } from "./reactive";
import { list } from "./spec";
import { StaticContext, WidgetCard } from "./WidgetCard";

const panelSwitch: Variants = {
  hidden: { opacity: 0, y: 4 },
  shown: { opacity: 1, y: 0, transition: fade },
};

interface Panel {
  label: string;
  text?: string;
  blocks?: unknown;
}

function usePanels(props: WidgetProps) {
  const panels = list<Panel>(props.spec.data.panels, "label");
  const { scope } = useScope(props.spec.data);
  const body = (p: Panel) => <Blocks text={p.text} blocks={p.blocks} scope={scope} host={props} />;
  const title = props.spec.title && fillTemplate(props.spec.title, scope.vars);
  return { panels, scope, body, title };
}

export function Columns(props: WidgetProps) {
  const { panels, scope, body, title } = usePanels(props);
  return (
    <WidgetCard title={title} kind="columns">
      <Controls data={props.spec.data} scope={scope} />
      <div className={`wcolumns count-${panels.length}`}>
        {panels.map((p, i) => (
          <section key={i} className="wcolumn">
            <h5>{fillTemplate(p.label, scope.vars)}</h5>
            {body(p)}
          </section>
        ))}
      </div>
    </WidgetCard>
  );
}

/** Every panel below the other, for a picture of the card. */
function AllPanels(props: WidgetProps & { kind: string }) {
  const { panels, scope, body, title } = usePanels(props);
  return (
    <WidgetCard title={title} kind={props.kind}>
      <Controls data={props.spec.data} scope={scope} />
      <div className="wcolumns wstack">
        {panels.map((p, i) => (
          <section key={i} className="wcolumn">
            <h5>{fillTemplate(p.label, scope.vars)}</h5>
            {body(p)}
          </section>
        ))}
      </div>
    </WidgetCard>
  );
}

export function Tabs(props: WidgetProps) {
  return useContext(StaticContext) ? <AllPanels {...props} kind="tabs" /> : <LiveTabs {...props} />;
}

export function Accordion(props: WidgetProps) {
  return useContext(StaticContext) ? <AllPanels {...props} kind="accordion" /> : <LiveAccordion {...props} />;
}

function LiveTabs(props: WidgetProps) {
  const { panels, scope, body, title } = usePanels(props);
  const [active, setActive] = useState(0);
  // Opened panels stay mounted, so what the user did in them survives switching.
  const [opened, setOpened] = useState(() => new Set([0]));
  const id = useId();
  const open = (i: number) => {
    setActive(i);
    setOpened((s) => new Set(s).add(i));
  };
  const onKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const d = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
    if (!d || !panels.length) return;
    e.preventDefault();
    const next = (active + d + panels.length) % panels.length;
    open(next);
    (e.currentTarget.children[next] as HTMLElement).focus();
  };
  // A segmented control beside the title: the choice of view belongs to the heading.
  const switcher = (
    <div className="segmented sm wtabs" role="tablist" onKeyDown={onKey}>
      {panels.map((p, i) => (
        <button key={i} type="button" role="tab" id={`${id}-t${i}`} aria-controls={`${id}-p${i}`} aria-selected={i === active} tabIndex={i === active ? 0 : -1} className={i === active ? "on" : ""} onClick={() => open(i)}>
          {i === active && <motion.span layoutId={`${id}-pill`} className="segmented-pill" transition={spring} />}
          <span className="segmented-label">{p.label}</span>
        </button>
      ))}
    </div>
  );
  return (
    <WidgetCard title={title} kind="tabs" status={panels.length > 0 ? switcher : undefined}>
      <Controls data={props.spec.data} scope={scope} />
      {panels.map((p, i) =>
        opened.has(i) ? (
          <motion.div
            key={i}
            role="tabpanel"
            id={`${id}-p${i}`}
            aria-labelledby={`${id}-t${i}`}
            hidden={i !== active}
            // The first panel arrives with the card; later ones slide in when chosen.
            initial={i === 0 ? false : "hidden"}
            animate={i === active ? "shown" : "hidden"}
            variants={panelSwitch}
          >
            {body(p)}
          </motion.div>
        ) : null,
      )}
    </WidgetCard>
  );
}

function LiveAccordion(props: WidgetProps) {
  const { panels, scope, body, title } = usePanels(props);
  const [open, setOpen] = useState(() => new Set<number>());
  const [opened, setOpened] = useState(() => new Set<number>());
  const id = useId();
  // Height is not a transform: reduced motion has to be asked for.
  const reduced = useReducedMotion();
  const toggle = (i: number) => {
    setOpen((s) => {
      const next = new Set(s);
      if (!next.delete(i)) next.add(i);
      return next;
    });
    setOpened((s) => new Set(s).add(i));
  };
  return (
    <WidgetCard title={title} kind="accordion">
      <Controls data={props.spec.data} scope={scope} />
      <div className="waccordion">
        {panels.map((p, i) => (
          <section key={i}>
            <button type="button" className="waccordion-head" aria-expanded={open.has(i)} aria-controls={`${id}-${i}`} onClick={() => toggle(i)}>
              <ChevronDown size={14} />
              <span>{p.label}</span>
            </button>
            {opened.has(i) && (
              // Stays mounted once opened, so what the user did inside survives closing.
              <motion.div
                id={`${id}-${i}`}
                inert={!open.has(i)}
                variants={reduced ? instantCollapse : collapse}
                initial="closed"
                animate={open.has(i) ? "open" : "closed"}
                style={{ overflow: "hidden" }}
              >
                <div className="waccordion-body">{body(p)}</div>
              </motion.div>
            )}
          </section>
        ))}
      </div>
    </WidgetCard>
  );
}
