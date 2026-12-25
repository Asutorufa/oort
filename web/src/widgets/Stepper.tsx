import { useContext, useState } from "react";
import { useT } from "../i18n";
import { Blocks } from "./Blocks";
import { fillTemplate } from "./format";
import type { WidgetProps } from "./protocol";
import { Controls, useScope } from "./reactive";
import { isObj, list, str, type Obj } from "./spec";
import { StaticContext, WidgetCard } from "./WidgetCard";

interface Step {
  title: string;
  text?: string;
  blocks?: unknown;
  values?: Obj;
}

/** One step of a picture of the card, with the values it starts from. */
function StaticStep({ step, n, host }: { step: Step; n: number; host: WidgetProps }) {
  const { scope } = useScope(host.spec.data, isObj(step.values) ? step.values : undefined);
  return (
    <section className="wstep-body wcolumn">
      <h5>
        {n}. {fillTemplate(step.title, scope.vars)}
      </h5>
      <Blocks text={step.text} blocks={step.blocks} scope={scope} host={host} />
    </section>
  );
}

/** A guided walkthrough: previous, next and start over, with variables that each step sets. */
export function Stepper(props: WidgetProps) {
  if (!useContext(StaticContext)) return <LiveStepper {...props} />;
  return (
    <WidgetCard title={props.spec.title} kind="stepper">
      <div className="wcolumns wstack">
        {list<Step>(props.spec.data.steps, "title").map((s, i) => (
          <StaticStep key={i} step={s} n={i + 1} host={props} />
        ))}
      </div>
    </WidgetCard>
  );
}

function LiveStepper(props: WidgetProps) {
  const steps = list<Step>(props.spec.data.steps, "title");
  const [at, setAt] = useState(0);
  const current = Math.min(at, Math.max(steps.length - 1, 0));
  const step = steps[current];
  const { scope, reset } = useScope(props.spec.data, isObj(step?.values) ? step.values : undefined);
  const t = useT();

  const go = (i: number) => {
    // What the next step sets wins over earlier changes to the same variables.
    if (isObj(steps[i]?.values)) reset(Object.keys(steps[i].values));
    setAt(i);
  };

  return (
    <WidgetCard title={props.spec.title} kind="stepper" status={steps.length > 0 ? <span className="muted wstep-count">{t("widget.stepProgress", { n: current + 1, total: steps.length })}</span> : undefined}>
      <ol className="wsteps">
        {steps.map((s, i) => (
          <li key={i} className={i === current ? "on" : i < current ? "past" : ""}>
            <button type="button" aria-current={i === current ? "step" : undefined} aria-label={str(s.title)} title={str(s.title)} onClick={() => go(i)}>
              <span />
            </button>
          </li>
        ))}
      </ol>
      {step && (
        <div className="wstep-body" aria-live="polite">
          <h5>{fillTemplate(step.title, scope.vars)}</h5>
          <Controls data={props.spec.data} scope={scope} />
          <Blocks key={current} text={step.text} blocks={step.blocks} scope={scope} host={props} />
        </div>
      )}
      <div className="wactions">
        <button type="button" className="btn small" disabled={current === 0} onClick={() => go(current - 1)}>
          {t("widget.stepPrev")}
        </button>
        <button type="button" className="btn primary small" disabled={current >= steps.length - 1} onClick={() => go(current + 1)}>
          {t("widget.stepNext")}
        </button>
        <span className="spacer" />
        <button
          type="button"
          className="btn ghost small"
          onClick={() => {
            reset();
            setAt(0);
          }}
        >
          {t("widget.stepReset")}
        </button>
      </div>
    </WidgetCard>
  );
}
