/** How a `run_command` ran, from the `sandbox: …` line its result starts with. */
export interface SandboxRun {
  driver: string;
  network: "offline" | "network" | "domains" | "unsandboxed";
  blocked: "network" | "filesystem" | null;
}

export function parseSandboxRun(content: string | undefined | null): SandboxRun | null {
  if (!content) return null;
  const m = /^sandbox: (\S+) \((offline|network|domains|unsandboxed)\)$/m.exec(content);
  if (!m) return null;
  const b = /^\[sandbox-blocked: (network|filesystem)\]/m.exec(content);
  return { driver: m[1], network: m[2] as SandboxRun["network"], blocked: (b?.[1] as SandboxRun["blocked"]) ?? null };
}
