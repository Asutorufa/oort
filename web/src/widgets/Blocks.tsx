/** The content of a panel or a step: Markdown (with `{{ expr }}`) and nested widgets. */
import type { ComponentType } from "react";
import { Markdown } from "../components/chat/LazyMarkdown";
import { DataTable } from "./DataTable";
import { Diagram } from "./Diagram";
import { fillTemplate } from "./format";
import { MetricsChart } from "./MetricsChart";
import type { WidgetProps } from "./protocol";
import { ScopeContext, type Scope } from "./reactive";
import { isObj, list, str, type Obj } from "./spec";
import { Stepper } from "./Stepper";
import { NestedContext } from "./WidgetCard";

interface Block {
  type: string;
  title?: string;
  text?: string;
  data?: Obj;
}

const NESTED: Record<string, () => ComponentType<WidgetProps>> = {
  // Lazy lookups: Stepper imports this module too.
  metrics_chart: () => MetricsChart,
  data_table: () => DataTable,
  interactive_diagram: () => Diagram,
  stepper: () => Stepper,
};

export function Blocks({ text, blocks, scope, host }: { text?: unknown; blocks?: unknown; scope: Scope; host: WidgetProps }) {
  const markdown = (source: unknown) => str(source) && <Markdown text={fillTemplate(str(source), scope.vars)} streaming={host.streaming} />;
  return (
    <ScopeContext.Provider value={scope}>
      <NestedContext.Provider value={true}>
        <div className="widget-blocks">
          {markdown(text)}
          {list<Block>(blocks, "type").map((b, i) => {
            if (b.type === "markdown") return <div key={i}>{markdown(b.text)}</div>;
            if (!Object.hasOwn(NESTED, b.type) || !isObj(b.data)) return null;
            const C = NESTED[b.type]();
            return <C key={i} {...host} spec={{ widget_type: b.type, title: str(b.title) || undefined, data: b.data }} response={undefined} responses={undefined} />;
          })}
        </div>
      </NestedContext.Provider>
    </ScopeContext.Provider>
  );
}
