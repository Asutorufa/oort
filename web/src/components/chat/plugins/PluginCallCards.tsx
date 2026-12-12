import type { ToolCall, ToolResult } from "../../../api/types";
import { CheckIcon, PuzzleIcon, ShieldIcon } from "../../../brand/Icons";
import { useT } from "../../../i18n";
import { shownCall } from "../../../lib/toolCall";
import { rendererName, usePluginUi } from "./context";

/** `write_file("src/hooks.rs")`: the tool with its first text argument. */
function callText(call: ToolCall): string {
  const { name, arguments: args } = shownCall(call);
  const first = args && typeof args === "object" ? Object.values(args).find((v) => typeof v === "string" && v) : undefined;
  const text = typeof first === "string" ? first.split("\n")[0] : "";
  return `${name.replace(" · ", ":")}(${text ? JSON.stringify(text.length > 80 ? `${text.slice(0, 79)}…` : text) : ""})`;
}

/**
 * What plugins did to the calls of one step (#43): a hook that blocked or changed a call, and
 * results a plugin draws itself. The calls keep their own rows in the timeline above.
 */
export function PluginCallCards({ calls, results }: { calls: ToolCall[]; results: Map<string, ToolResult> }) {
  const t = useT();
  const { hooks, rendererFor, open } = usePluginUi();
  return calls.flatMap((call) => {
    const runs = hooks.get(call.id) ?? [];
    const result = results.get(call.id);
    const blocked = runs.find((r) => r.action === "block");
    const changed = runs.filter((r) => r.action === "modify" || r.action === "append" || r.action === "error");
    const renderer = result && !result.is_error ? rendererFor(call) : undefined;
    const out = [];
    if (blocked)
      out.push(
        <section key={`${call.id}:block`} className="pg-card blocked" title={blocked.detail ?? undefined}>
          <div className="pg-card-row">
            <span className="pg-card-title">
              <ShieldIcon size={15} />
              <span>{t("plug.blockedBy", { event: blocked.event })}</span>
            </span>
            <span className="mono pg-card-note">{blocked.plugin_id}</span>
          </div>
          <p className="mono">{callText(call)} → action: "block"</p>
        </section>,
      );
    else if (changed.length)
      out.push(
        <div key={`${call.id}:hook`} className="pg-card">
          <div className="pg-card-row">
            <span className="pg-card-title mono">
              <CheckIcon size={14} />
              <span>{callText(call)}</span>
            </span>
            {changed.map((r) => (
              <span key={r.id} className={`au-pill pg-pill ${r.action === "error" ? "danger" : ""}`} title={[r.plugin_id, r.detail].filter(Boolean).join("\n")}>
                {r.event} · {r.detail?.split("\n")[0] || r.action}
              </span>
            ))}
          </div>
        </div>,
      );
    if (renderer && result)
      out.push(
        <button key={`${call.id}:ui`} type="button" className="pg-card pg-open" onClick={() => open({ call, result, renderer, appended: runs.flatMap((r) => (r.action === "append" && r.detail ? [r.detail] : [])) })}>
          <span className="pg-card-title mono">
            <PuzzleIcon size={15} />
            <span>{rendererName(call)}</span>
          </span>
          <span className="au-pill">{t("plug.sandboxedUi")} →</span>
        </button>,
      );
    return out;
  });
}
