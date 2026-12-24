import { motion } from "motion/react";
import { Component, type ComponentType, type ReactNode } from "react";
import { currentLocale, translate } from "../i18n";
import { enter } from "../lib/motion";
import { ActionChips } from "./ActionChips";
import { ApprovalDiff } from "./ApprovalDiff";
import { DataTable } from "./DataTable";
import { Diagram } from "./Diagram";
import { InlineSandbox } from "./InlineSandbox";
import { InteractiveForm } from "./InteractiveForm";
import { MediaCards } from "./MediaCards";
import { MetricsChart } from "./MetricsChart";
import { Accordion, Columns, Tabs } from "./Panels";
import type { WidgetProps } from "./protocol";
import { Quiz } from "./Quiz";
import { Stepper } from "./Stepper";
import { WidgetCard } from "./WidgetCard";
import { WidgetSpecContext } from "./WidgetShare";

/** widget_type → component. Add new widgets here. */
export const WIDGETS: Record<string, ComponentType<WidgetProps>> = {
  metrics_chart: MetricsChart,
  data_table: DataTable,
  interactive_form: InteractiveForm,
  approval_diff: ApprovalDiff,
  action_chips: ActionChips,
  columns: Columns,
  tabs: Tabs,
  accordion: Accordion,
  interactive_diagram: Diagram,
  quiz: Quiz,
  stepper: Stepper,
  inline_html: InlineSandbox,
  inline_svg: InlineSandbox,
  media_cards: MediaCards,
};

/** Unknown widgets never break the chat: they show as collapsible JSON. */
function Fallback({ spec }: WidgetProps) {
  return (
    <details className="widget widget-unknown">
      <summary>
        {translate(currentLocale(), "widget.unknown")} <code>{spec.widget_type}</code>
      </summary>
      <pre className="json">{JSON.stringify(spec, null, 2)}</pre>
    </details>
  );
}

/** Model-written data that still manages to break a widget shows as JSON, and only there. */
class Boundary extends Component<{ spec: WidgetProps["spec"]; fallback: ReactNode; children: ReactNode }, { failed: boolean; spec: WidgetProps["spec"] | null }> {
  state = { failed: false, spec: null as WidgetProps["spec"] | null };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  // A newer version of the data (still streaming) gets another try.
  static getDerivedStateFromProps(props: { spec: WidgetProps["spec"] }, state: { spec: WidgetProps["spec"] | null }) {
    return props.spec === state.spec ? null : { failed: false, spec: props.spec };
  }
  render() {
    return this.state.failed ? this.props.fallback : this.props.children;
  }
}

/** The frame of a card whose type has not arrived yet. */
export function WidgetPlaceholder({ title }: { title?: string }) {
  return (
    <WidgetCard title={title} kind="building">
      <div className="widget-skeleton" role="status" aria-label={translate(currentLocale(), "widget.building")}>
        <span />
        <span />
        <span />
      </div>
    </WidgetCard>
  );
}

export function Widget(props: WidgetProps) {
  const known = Object.hasOwn(WIDGETS, props.spec.widget_type);
  if (!known && props.streaming) return <WidgetPlaceholder title={props.spec.title} />;
  const C = known ? WIDGETS[props.spec.widget_type] : Fallback;
  return (
    // Cards already in the history appear at once: the thread's `AnimatePresence initial={false}` covers them.
    <motion.div variants={enter} initial="hidden" animate="shown" className={`widget-host ${props.streaming ? "streaming" : ""}`} aria-busy={props.streaming || undefined}>
      <Boundary spec={props.spec} fallback={<Fallback {...props} />}>
        <WidgetSpecContext.Provider value={props.streaming ? null : props.spec}>
          <C {...props} />
        </WidgetSpecContext.Provider>
      </Boundary>
    </motion.div>
  );
}
