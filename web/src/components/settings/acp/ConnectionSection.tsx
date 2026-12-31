import type { Dispatch, SetStateAction } from "react";
import type { AcpOptions, ExternalAgentProtocol } from "../../../api/acp";
import { machineHint, machineLabel, useMachines } from "../../../hooks/useMachines";
import { useT } from "../../../i18n";
import type { AcpForm, AcpKind } from "../../../lib/acpForm";
import { Field, LinesEditor, Toggle } from "../../forms";
import { SegmentedControl, Select } from "../../ui";

export type SetField = <K extends keyof AcpForm>(k: K, v: AcpForm[K]) => void;
export type SetOption = <K extends keyof AcpOptions>(k: K, v: AcpOptions[K]) => void;

/** Codex app-server is one command, so choosing it fills in an empty form. */
function withProtocol(f: AcpForm, protocol: ExternalAgentProtocol): AcpForm {
  const options = { ...f.options, protocol };
  return protocol === "codex_app_server" && !f.command.trim() && f.args.length === 0
    ? { ...f, kind: "stdio", command: "codex", args: ["app-server", "--listen", "stdio://"], options }
    : { ...f, options };
}

/** Name, protocol and how the agent is reached. */
export function ConnectionSection({ agentId, form, setForm, set, setOpt }: { agentId?: string; form: AcpForm; setForm: Dispatch<SetStateAction<AcpForm>>; set: SetField; setOpt: SetOption }) {
  const t = useT();
  const { machines } = useMachines();
  const cwd = (
    <Field label={t("acp.field.cwd")} hint={t("acp.field.cwdHint")}>
      <input className="mono" value={form.cwd_override} placeholder="~/repos" spellCheck={false} autoCapitalize="off" onChange={(e) => set("cwd_override", e.target.value)} />
    </Field>
  );
  const args = (
    <Field label={t("acp.field.args")} hint={t("acp.field.argsHint")}>
      <LinesEditor key={agentId} value={form.args} onChange={(v) => set("args", v)} placeholder={"-y\n@agentclientprotocol/claude-agent-acp"} />
    </Field>
  );
  return (
    <section className="acp-section">
      <div className="acp-section-head">
        <h2>{t("acp.connection.title")}</h2>
      </div>
      <Field label={t("acp.field.name")}>
        <input value={form.name} placeholder="Claude Code" onChange={(e) => set("name", e.target.value)} />
      </Field>
      <Toggle checked={form.enabled} onChange={(v) => set("enabled", v)} label={t("acp.enabled")} description={t("acp.enabledHint")} />
      <Field label={t("acp.protocol.label")} hint={t(form.options.protocol === "codex_app_server" ? "acp.protocol.codexHint" : "acp.protocol.acpHint")}>
        <SegmentedControl<ExternalAgentProtocol>
          size="sm"
          ariaLabel={t("acp.protocol.label")}
          value={form.options.protocol ?? "acp"}
          onChange={(p) => setForm((f) => withProtocol(f, p))}
          options={[
            { value: "acp", label: t("acp.protocol.acp") },
            { value: "codex_app_server", label: t("acp.protocol.codexAppServer") },
          ]}
        />
      </Field>
      <Field label={t("acp.field.transport")}>
        <SegmentedControl<AcpKind>
          size="sm"
          ariaLabel={t("acp.field.transport")}
          value={form.kind}
          onChange={(v) => set("kind", v)}
          options={[
            { value: "stdio", label: t("acp.transport.stdio") },
            { value: "machine", label: t("node.root.remote") },
            { value: "remote", label: t("acp.transport.http") },
          ]}
        />
      </Field>
      {form.kind === "stdio" && (
        <>
          <Field label={t("acp.field.command")}>
            <input className="mono" value={form.command} placeholder="npx" spellCheck={false} autoCapitalize="off" onChange={(e) => set("command", e.target.value)} />
          </Field>
          {args}
          <div className="grid2">
            {cwd}
            <Field label={t("acp.field.sandbox")}>
              <Select<string>
                value={form.options.sandbox_driver ?? "none"}
                onChange={(v) => setOpt("sandbox_driver", v === "none" ? null : v)}
                options={[
                  { value: "none", label: t("acp.field.sandboxNone") },
                  { value: "auto", label: "auto" },
                  { value: "seatbelt", label: "seatbelt" },
                  { value: "bwrap", label: "bubblewrap" },
                  { value: "srt", label: "srt" },
                  { value: "docker", label: "docker" },
                ]}
              />
            </Field>
          </div>
        </>
      )}
      {form.kind === "machine" && (
        <>
          <div className="grid2">
            <Field label={t("node.root.remote")}>
              <Select<string>
                value={form.place || null}
                placeholder={t("node.root.pick")}
                onChange={(v) => set("place", v)}
                options={machines.map((m) => ({ value: m.place, label: machineLabel(t, m), tag: machineHint(t, m) }))}
              />
            </Field>
            <Field label={t("acp.field.remoteCommand")}>
              <input className="mono" value={form.command} placeholder="codex-acp" spellCheck={false} autoCapitalize="off" onChange={(e) => set("command", e.target.value)} />
            </Field>
          </div>
          {args}
          {cwd}
        </>
      )}
      {form.kind === "remote" && (
        <>
          <Field label={t("acp.field.url")}>
            <input
              className="mono"
              value={form.url}
              placeholder={form.remote_proto === "ws" ? "ws://127.0.0.1:8787/acp" : "https://acp.lan.local:8787/rpc"}
              spellCheck={false}
              autoCapitalize="off"
              onChange={(e) => {
                const url = e.target.value;
                setForm((f) => ({ ...f, url, remote_proto: /^wss?:/i.test(url) ? "ws" : /^https?:/i.test(url) ? "http" : f.remote_proto }));
              }}
            />
          </Field>
          <div className="grid2">
            <Field label={t("acp.field.protocol")}>
              <SegmentedControl<"http" | "ws">
                size="sm"
                ariaLabel={t("acp.field.protocol")}
                value={form.remote_proto}
                onChange={(v) => set("remote_proto", v)}
                options={[
                  { value: "http", label: "Streamable HTTP" },
                  { value: "ws", label: "WebSocket" },
                ]}
              />
            </Field>
            <Field label={t("acp.field.tls")}>
              <SegmentedControl<"verify" | "skip">
                size="sm"
                ariaLabel={t("acp.field.tls")}
                value={form.tls_insecure_skip_verify ? "skip" : "verify"}
                onChange={(v) => set("tls_insecure_skip_verify", v === "skip")}
                options={[
                  { value: "verify", label: t("acp.tls.verify") },
                  { value: "skip", label: t("acp.tls.skip") },
                ]}
              />
            </Field>
          </div>
        </>
      )}
    </section>
  );
}
