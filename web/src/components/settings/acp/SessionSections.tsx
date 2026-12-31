import { mcpServers } from "../../../api";
import type { AcpOptions, AcpProbe, ForwardMcp, PermissionPolicy } from "../../../api/acp";
import { useResource } from "../../../hooks/useResource";
import { useT } from "../../../i18n";
import { Field, Toggle } from "../../forms";
import { Checkbox, SegmentedControl, Select } from "../../ui";
import type { SetOption } from "./ConnectionSection";

/** One default of new chats: a menu of what the last test found, else free text. */
function DefaultField({ label, hint, value, found, placeholder, onChange }: { label: string; hint: string; value?: string | null; found: { value: string; name: string }[]; placeholder: string; onChange: (v: string | null) => void }) {
  const t = useT();
  return (
    <Field label={label} hint={hint}>
      {found.length > 0 ? (
        <Select<string>
          value={value ?? ""}
          onChange={(v) => onChange(v || null)}
          options={[{ value: "", label: t("common.none") }, ...found.map((o) => ({ value: o.value, label: `${o.name} (${o.value})` }))]}
        />
      ) : (
        <input className="mono" value={value ?? ""} placeholder={placeholder} onChange={(e) => onChange(e.target.value || null)} />
      )}
    </Field>
  );
}

/** What new chats of the agent start with. */
export function DefaultsSection({ options, setOpt, probe }: { options: AcpOptions; setOpt: SetOption; probe: AcpProbe | null }) {
  const t = useT();
  const model = probe?.config_options?.find((o) => o.category === "model" && o.type === "select");
  const thought = probe?.config_options?.find((o) => o.type === "select" && (o.category === "thought_level" || o.id === "thought_level" || o.id === "reasoning_effort"));
  return (
    <section className="acp-section">
      <div className="acp-section-head">
        <h2>{t("acp.defaults.title")}</h2>
      </div>
      <div className="grid2">
        <DefaultField
          label={t("acp.field.defaultMode")}
          hint={t("acp.field.defaultModeHint")}
          value={options.default_mode}
          found={(probe?.modes ?? []).map((m) => ({ value: m.id, name: m.name }))}
          placeholder="default"
          onChange={(v) => setOpt("default_mode", v)}
        />
        <DefaultField
          label={t("acp.field.defaultModel")}
          hint={t("acp.field.defaultModelHint")}
          value={options.default_model}
          found={model?.type === "select" ? model.options : []}
          placeholder={t("common.none")}
          onChange={(v) => setOpt("default_model", v)}
        />
        <DefaultField
          label={t("acp.field.defaultThoughtLevel")}
          hint={t("acp.field.defaultThoughtLevelHint")}
          value={options.default_thought_level}
          found={thought?.type === "select" ? thought.options : []}
          placeholder={t("common.none")}
          onChange={(v) => setOpt("default_thought_level", v)}
        />
        <Field label={t("acp.field.permission")} hint={t("acp.field.permissionHint")}>
          <Select<PermissionPolicy>
            value={options.permission_policy}
            onChange={(v) => setOpt("permission_policy", v)}
            options={[
              { value: "ask", label: t("acp.permission.ask") },
              { value: "auto_allow_readonly", label: t("acp.permission.readonly") },
              { value: "delegate", label: t("acp.permission.delegate") },
            ]}
          />
        </Field>
      </div>
    </section>
  );
}

/** The MCP servers the agent gets, Oort's own one among them, and what that one may do. */
export function McpSection({ options, setOpt, ssh }: { options: AcpOptions; setOpt: SetOption; ssh: boolean }) {
  const t = useT();
  const servers = useResource(mcpServers.list).data ?? [];
  const control = options.session_control ?? "off";
  return (
    <section className="acp-section">
      <div className="acp-section-head">
        <h2>{t("acp.mcp.title")}</h2>
      </div>
      <Field label={t("acp.field.forwardMcp")} hint={t("acp.field.forwardMcpHint")}>
        <SegmentedControl<ForwardMcp>
          size="sm"
          ariaLabel={t("acp.field.forwardMcp")}
          value={options.forward_mcp}
          onChange={(v) => setOpt("forward_mcp", v)}
          options={[
            { value: "none", label: t("acp.forward.none") },
            { value: "selected", label: t("acp.forward.selected") },
            { value: "all", label: t("acp.forward.all") },
          ]}
        />
      </Field>
      {options.forward_mcp === "selected" && servers.length > 0 && (
        <div className="acp-mcp-list">
          {servers.map((s) => {
            // An active plugin's servers always go along (`plugin:<id>:<name>`).
            const plugin = s.id.startsWith("plugin:");
            return (
              <Checkbox
                key={s.id}
                checked={(plugin && s.is_enabled) || options.forward_mcp_ids.includes(s.id)}
                disabled={plugin}
                onChange={(on) => setOpt("forward_mcp_ids", on ? [...options.forward_mcp_ids, s.id] : options.forward_mcp_ids.filter((x) => x !== s.id))}
                label={plugin ? t("acp.forward.pluginServer", { name: s.name }) : s.name}
              />
            );
          })}
        </div>
      )}
      <Toggle
        checked={options.expose_oort_internal_mcp}
        onChange={(v) => setOpt("expose_oort_internal_mcp", v)}
        label={t("acp.field.internalMcp")}
        description={t("acp.field.internalMcpHint")}
      />
      {options.expose_oort_internal_mcp && (
        <>
          <div className="grid2">
            <Field label={t("acp.field.sessionControl")} hint={t("acp.field.sessionControlHint")}>
              <SegmentedControl
                size="sm"
                ariaLabel={t("acp.field.sessionControl")}
                value={control}
                onChange={(v) => setOpt("session_control", v)}
                options={[
                  { value: "off", label: t("acp.sessionControl.off") },
                  { value: "read_only", label: t("acp.sessionControl.readOnly") },
                  { value: "control", label: t("acp.sessionControl.control") },
                ]}
              />
            </Field>
            {control !== "off" && (
              <Field label={t("acp.field.sessionControlScope")}>
                <SegmentedControl
                  size="sm"
                  ariaLabel={t("acp.field.sessionControlScope")}
                  value={options.session_control_scope ?? "same_project"}
                  onChange={(v) => setOpt("session_control_scope", v)}
                  options={[
                    { value: "same_project", label: t("acp.sessionControlScope.sameProject") },
                    { value: "all", label: t("acp.sessionControlScope.all") },
                  ]}
                />
              </Field>
            )}
          </div>
          {ssh && <Toggle checked={options.ssh_reverse_mcp} onChange={(v) => setOpt("ssh_reverse_mcp", v)} label={t("acp3.caps.ssh")} description={t("acp3.caps.sshHint")} />}
          {ssh && options.ssh_reverse_mcp && (
            <div className="grid2">
              <Field label={t("acp3.caps.sshPort")} hint={t("acp3.caps.sshPortHint")}>
                <input
                  className="mono"
                  inputMode="numeric"
                  value={options.ssh_reverse_port ? String(options.ssh_reverse_port) : ""}
                  onChange={(e) => {
                    const n = Number(e.target.value.replace(/\D/g, ""));
                    setOpt("ssh_reverse_port", n > 0 && n < 65536 ? n : null);
                  }}
                />
              </Field>
            </div>
          )}
        </>
      )}
    </section>
  );
}
