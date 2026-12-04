/**
 * A foreground `run_command` result, split into its parts (see `command_output` in
 * `oort_tools::workspace_backend`):
 *
 * ```text
 * [Timed out after Ns (process group killed).]
 * [sandbox: <driver> (<mode>)]
 * exit_code: <n|null>, timed_out: <bool>
 * [stdout]
 * …
 * [stderr]
 * …
 * [sandbox-blocked: …] advice
 * ```
 */
export interface CommandResult {
  exitCode: number | null;
  timedOut: boolean;
  stdout: string;
  stderr: string;
  /** Anything after the output (sandbox advice, truncation notices). */
  notes: string;
}

const STATUS = /^exit_code: (-?\d+|null), timed_out: (true|false)$/m;

export function parseCommandResult(content: string | undefined | null): CommandResult | null {
  if (!content) return null;
  const m = STATUS.exec(content);
  if (!m) return null;
  let rest = content.slice(m.index + m[0].length);
  let notes = "";
  const blocked = rest.lastIndexOf("\n[sandbox-blocked: ");
  if (blocked >= 0) {
    notes = rest.slice(blocked + 1);
    rest = rest.slice(0, blocked);
  }
  let stdout = "";
  let stderr = "";
  if (rest.startsWith("\n[stdout]\n")) {
    rest = rest.slice("\n[stdout]\n".length);
    const err = rest.lastIndexOf("\n[stderr]\n");
    if (err >= 0) {
      stdout = rest.slice(0, err);
      stderr = rest.slice(err + "\n[stderr]\n".length);
    } else {
      stdout = rest;
    }
  } else if (rest.startsWith("\n[stderr]\n")) {
    stderr = rest.slice("\n[stderr]\n".length);
  } else if (rest.trim()) {
    notes = notes ? `${rest.trim()}\n${notes}` : rest.trim();
  }
  return { exitCode: m[1] === "null" ? null : Number(m[1]), timedOut: m[2] === "true", stdout, stderr, notes };
}

/** The first line of a command, for the one-line row. */
export function commandHeadline(command: string): string {
  const lines = command.trim().split("\n");
  return lines.length > 1 ? `${lines[0]} …` : (lines[0] ?? "");
}
