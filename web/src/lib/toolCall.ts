import type { ToolCall, ToolResult, UiCall } from "../api/types";

/**
 * The call a widget or canvas renders: the result's canonical `ui_call` when it has one (an
 * ACP agent's call through Oort's MCP bridge), else the call as recorded (native calls, and
 * every call still running).
 */
export function effectiveUiCall(call: ToolCall, result?: ToolResult | null): UiCall {
  return result?.ui_call ?? { name: call.name, arguments: call.arguments };
}

/** What to show for a call: a proxied MCP call is presented as the tool it runs. */
export function shownCall(call: ToolCall): { name: string; arguments: unknown } {
  if (call.name === "call_mcp_tool") {
    const args = (call.arguments ?? {}) as { server?: unknown; tool_name?: unknown; arguments?: unknown };
    if (typeof args.server === "string" && typeof args.tool_name === "string") {
      return { name: `${args.server} · ${args.tool_name}`, arguments: args.arguments ?? {} };
    }
  }
  return { name: call.name.replace("__", " · "), arguments: call.arguments };
}
