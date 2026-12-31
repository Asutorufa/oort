import { DEFAULT_OPTIONS, type AcpAgent, type AcpAgentInput, type AcpOptions, type AcpTransport } from "../api/acp";
import { nodeIdOf, placeOfRoot, type Place } from "./place";

/** `machine`: a command on an SSH host or a remote node. */
export type AcpKind = "stdio" | "machine" | "remote";

/** Everything the form edits; the transport fields of the other kinds are kept while switching. */
export interface AcpForm {
  name: string;
  enabled: boolean;
  kind: AcpKind;
  command: string;
  args: string[];
  env: Record<string, string>;
  inherit_env: boolean;
  cwd_override: string;
  place: Place;
  remote_proto: "http" | "ws";
  url: string;
  headers: Record<string, string>;
  tls_insecure_skip_verify: boolean;
  options: AcpOptions;
}

export const blankForm: AcpForm = {
  name: "",
  enabled: true,
  kind: "stdio",
  command: "",
  args: [],
  env: {},
  inherit_env: true,
  cwd_override: "",
  place: "",
  remote_proto: "http",
  url: "",
  headers: {},
  tls_insecure_skip_verify: false,
  options: DEFAULT_OPTIONS,
};

export function toForm(name: string, enabled: boolean, t: AcpTransport, options: Partial<AcpOptions> = {}): AcpForm {
  const f: AcpForm = { ...blankForm, name, enabled, options: { ...DEFAULT_OPTIONS, ...options } };
  switch (t.type) {
    case "stdio":
      return { ...f, kind: "stdio", command: t.command, args: t.args ?? [], env: t.env ?? {}, inherit_env: t.inherit_env ?? true, cwd_override: t.cwd_override ?? "" };
    case "ssh":
    case "node":
      return { ...f, kind: "machine", place: placeOfRoot(t), command: t.command, args: t.args ?? [], env: t.env ?? {}, cwd_override: t.cwd_override ?? "" };
    default:
      return { ...f, kind: "remote", remote_proto: t.type, url: t.url, headers: t.headers ?? {}, tls_insecure_skip_verify: !!t.tls_insecure_skip_verify };
  }
}

const machine = (p: Place) => {
  const node = nodeIdOf(p);
  return node ? { type: "node" as const, remote_node_id: node } : { type: "ssh" as const, ssh_host_id: p };
};

export function toInput(f: AcpForm): AcpAgentInput {
  const cwd = f.cwd_override.trim() || null;
  const transport: AcpTransport =
    f.kind === "stdio"
      ? { type: "stdio", command: f.command.trim(), args: f.args, env: f.env, inherit_env: f.inherit_env, cwd_override: cwd }
      : f.kind === "machine"
        ? { ...machine(f.place), command: f.command.trim(), args: f.args, env: f.env, cwd_override: cwd }
        : { type: f.remote_proto, url: f.url.trim(), headers: f.headers, tls_insecure_skip_verify: f.tls_insecure_skip_verify };
  const sandbox = f.kind === "stdio" ? (f.options.sandbox_driver ?? null) : null;
  return { name: f.name.trim(), enabled: f.enabled, transport, options: { ...f.options, sandbox_driver: sandbox } };
}

/** The form of a saved agent. */
export const formOf = (a: AcpAgent): AcpForm => toForm(a.name, a.enabled, a.transport, a.options);

/** Whether saving `f` would change `a`. */
export const isEdited = (f: AcpForm, a: AcpAgent): boolean => JSON.stringify(toInput(f)) !== JSON.stringify(toInput(formOf(a)));
