import type { DiffHunk, DiffLine } from "../../../api/workspaceWorkbench";

export interface SplitRow {
  left: DiffLine | null;
  right: DiffLine | null;
}

/** Pairs deletion and addition runs within a hunk into side-by-side rows. */
export function buildSplitRows(lines: DiffLine[]): SplitRow[] {
  const rows: SplitRow[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (line.kind === "context") {
      rows.push({ left: line, right: line });
      i += 1;
      continue;
    }
    const dels: DiffLine[] = [];
    const adds: DiffLine[] = [];
    while (i < lines.length && lines[i].kind === "del") {
      dels.push(lines[i]);
      i += 1;
    }
    while (i < lines.length && lines[i].kind === "add") {
      adds.push(lines[i]);
      i += 1;
    }
    const n = Math.max(dels.length, adds.length);
    for (let k = 0; k < n; k++) {
      rows.push({ left: dels[k] ?? null, right: adds[k] ?? null });
    }
  }
  return rows;
}

/** Formats an editor selection into `@path:Lstart-Lend` (or `@root/path:Lstart`). */
export function formatSelectionRef(path: string, startLine: number, endLine: number, root?: string): string {
  const fullPath = root ? `${root}/${path}` : path;
  const lo = Math.min(startLine, endLine);
  const hi = Math.max(startLine, endLine);
  return lo === hi ? `@${fullPath}:L${lo}` : `@${fullPath}:L${lo}-L${hi}`;
}

/** Formats an inline diff review comment for sending to the Agent. */
export function formatInlineReviewPrompt(
  path: string,
  hunk: DiffHunk,
  comment: string,
  root?: string,
): string {
  const start = hunk.new_start || hunk.old_start;
  const end = start + Math.max(hunk.new_count, 1) - 1;
  const ref = formatSelectionRef(path, start, end, root);
  return `Review comment on ${ref} (${hunk.header}):\n${comment.trim()}`;
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function languageLabelFor(path: string): string {
  const ext = path.split(".").pop()?.toLowerCase() ?? "";
  const map: Record<string, string> = {
    rs: "Rust",
    ts: "TypeScript",
    tsx: "TSX",
    js: "JavaScript",
    jsx: "JSX",
    json: "JSON",
    md: "Markdown",
    css: "CSS",
    html: "HTML",
    py: "Python",
    yml: "YAML",
    yaml: "YAML",
    toml: "TOML",
    sh: "Shell",
    sql: "SQL",
    go: "Go",
  };
  return map[ext] ?? (ext ? ext.toUpperCase() : "Text");
}
