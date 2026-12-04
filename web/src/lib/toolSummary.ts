/** What a tool-call row shows at a glance: its hint, its context bar and a readable result. */

export type ToolKind = "file" | "search" | "web" | "task" | "memory" | "plan" | "mcp" | "history" | "agent" | "time" | "other";

const KIND: Record<string, ToolKind> = {
  read_file: "file",
  write_file: "file",
  edit_file: "file",
  search_in_file: "search",
  glob: "search",
  grep_files: "search",
  web_fetch: "web",
  list_background_tasks: "task",
  read_background_task: "task",
  stop_background_task: "task",
  memory_save: "memory",
  memory_search: "memory",
  update_plan: "plan",
  configure_mcp_server: "mcp",
  call_mcp_tool: "mcp",
  read_tool_output: "file",
  search_session_history: "history",
  read_session_messages: "history",
  spawn_subagent: "agent",
  spawn_acp_subagent: "agent",
  current_time: "time",
};

export function toolKind(name: string): ToolKind {
  return KIND[name] ?? (name.includes("__") ? "mcp" : "other");
}

const obj = (v: unknown): Record<string, unknown> => (v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {});
const str = (v: unknown) => (typeof v === "string" && v.trim() ? v : null);
const oneLine = (s: string, max = 120) => {
  const line = s.replace(/\s+/g, " ").trim();
  return line.length > max ? `${line.slice(0, max - 1)}…` : line;
};

/** Argument keys that name what a call is about, most telling first. */
const HINT_KEYS = ["path", "file", "pattern", "query", "url", "task_id", "id", "name", "server", "command", "title", "content", "text"];

/** One short line naming what the call works on (`src/main.rs · L10–40`, `"TODO"`, `bg_1`). */
export function toolHint(name: string, args: unknown): string {
  const a = obj(args);
  switch (name) {
    case "read_file": {
      const p = str(a.path) ?? "";
      const from = typeof a.offset === "number" ? a.offset : typeof a.start_line === "number" ? a.start_line : null;
      const lim = typeof a.limit === "number" ? a.limit : null;
      const to = typeof a.end_line === "number" ? a.end_line : from != null && lim != null ? from + lim - 1 : null;
      return from != null ? `${p} · L${from}${to != null ? `–${to}` : ""}` : p;
    }
    case "search_in_file":
    case "grep_files": {
      const q = str(a.pattern) ?? str(a.query) ?? "";
      const where = str(a.path) ?? str(a.glob);
      return [q && `"${oneLine(q, 60)}"`, where].filter(Boolean).join(" · ");
    }
    case "glob":
      return [str(a.pattern), str(a.path)].filter(Boolean).join(" · ");
    case "update_plan":
      return Array.isArray(a.items) ? `${a.items.length} steps` : "";
  }
  for (const k of HINT_KEYS) {
    const v = str(a[k]);
    if (v) return oneLine(v);
  }
  for (const v of Object.values(a)) {
    const s = str(v);
    if (s) return oneLine(s);
  }
  return "";
}

/** Short scalar arguments for the panel's context bar (`offset: 32`, `wait_secs: 5`). */
export function contextArgs(args: unknown, skip: string[] = [], max = 4): [string, string][] {
  const out: [string, string][] = [];
  for (const [k, v] of Object.entries(obj(args))) {
    if (skip.includes(k) || k === "acp_locations") continue;
    if (typeof v === "number" || typeof v === "boolean") out.push([k, String(v)]);
    else if (typeof v === "string" && v.length <= 48 && !v.includes("\n")) out.push([k, v]);
    if (out.length >= max) break;
  }
  return out;
}

/** A `read_background_task` result. */
export interface BgRead {
  task_id: string;
  status: string;
  exit_code: number | null;
  offset: number;
  next_offset: number;
  total_bytes: number;
  output: string;
}

export function parseJson(content: string | undefined | null): unknown {
  if (!content) return undefined;
  const s = content.trim();
  if (!(s.startsWith("{") || s.startsWith("["))) return undefined;
  try {
    return JSON.parse(s);
  } catch {
    return undefined;
  }
}

export function parseBgRead(content: string | undefined | null): BgRead | null {
  const v = obj(parseJson(content));
  if (typeof v.task_id !== "string" || typeof v.output !== "string" || typeof v.next_offset !== "number") return null;
  return {
    task_id: v.task_id,
    status: String(v.status ?? ""),
    exit_code: typeof v.exit_code === "number" ? v.exit_code : null,
    offset: typeof v.offset === "number" ? v.offset : 0,
    next_offset: v.next_offset,
    total_bytes: typeof v.total_bytes === "number" ? v.total_bytes : v.next_offset,
    output: v.output,
  };
}

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MB`;
}

/**
 * The text worth reading in a result: a JSON object's `output` / `content` / `text` field when
 * that is all it carries, pretty JSON otherwise, or the text as it came.
 */
export function readableResult(content: string): { text: string; json: boolean } {
  const v = parseJson(content);
  if (v === undefined) return { text: content, json: false };
  const o = obj(v);
  for (const k of ["output", "content", "text"]) {
    if (typeof o[k] === "string" && Object.keys(o).length <= 3) return { text: o[k] as string, json: false };
  }
  return { text: JSON.stringify(v, null, 2), json: true };
}

/** Consecutive calls of one tool that fold into a single `×N` row. */
export function batchRuns<T extends { name: string }>(calls: T[], min = 3, never: string[] = []): T[][] {
  const runs: T[][] = [];
  for (const c of calls) {
    const last = runs[runs.length - 1];
    if (last && last[0].name === c.name && !never.includes(c.name)) last.push(c);
    else runs.push([c]);
  }
  return runs.flatMap((r) => (r.length >= min ? [r] : r.map((c) => [c])));
}
