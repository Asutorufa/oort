import type { ToolCall } from "../api/types";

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
