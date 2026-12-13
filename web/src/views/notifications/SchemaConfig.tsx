/**
 * A channel's `config_json`, as a form drawn from its kind's `config_schema` (#98): text,
 * numbers, switches, choices and masked secrets (which may be `env:NAME`). A schema without
 * properties gets a JSON editor.
 */
import { useEffect, useState } from "react";
import type { Channel, ChannelKind } from "../../api/notifications";
import { Select, Switch } from "../../components/ui";
import { useT } from "../../i18n";
import { isEnvRef, parseField, schemaFields, type SchemaField } from "../../lib/channelSchema";
import { BlurInput } from "./ChannelFields";

type Config = Record<string, unknown>;

/** One line, as the design shows it: `{ "endpoint": "…", "secret_ref": "••••••••" }`. */
const oneLine = (c: Config) => (Object.keys(c).length ? JSON.stringify(c, null, 1).replace(/\n\s*/g, " ") : "{}");

const text = (v: unknown) => (v === undefined || v === null ? "" : String(v));

function Field({ field, value, onChange }: { field: SchemaField; value: unknown; onChange: (v: unknown) => void }) {
  const t = useT();
  const [bad, setBad] = useState(false);
  const [envTyped, setEnvTyped] = useState(false);
  const save = (s: string) => {
    const v = parseField(field, s);
    setBad(v === null);
    setEnvTyped(isEnvRef(s.trim()));
    if (v !== null) onChange(v);
  };
  let input;
  switch (field.kind) {
    case "boolean":
      input = (
        <div className="ch-box">
          <span className="mono">{text(value ?? field.default) || "false"}</span>
          <Switch checked={value === undefined ? field.default === true : value === true} onChange={onChange} ariaLabel={field.title} />
        </div>
      );
      break;
    case "enum":
      input = (
        <Select<string>
          ariaLabel={field.title}
          value={text(value ?? field.default)}
          placeholder={t("ch.unset")}
          onChange={(v) => onChange(v === "" ? undefined : v)}
          options={[
            ...(field.required ? [] : [{ value: "", label: t("ch.unset") }]),
            ...(field.options ?? []).map((o) => ({ value: o, label: <span className="mono">{o}</span> })),
          ]}
        />
      );
      break;
    default:
      input = (
        <BlurInput
          mono={field.kind !== "text"}
          type={field.kind === "secret" && !envTyped ? "password" : "text"}
          invalid={bad}
          value={text(value)}
          placeholder={field.kind === "secret" ? "env:NAME" : text(field.default)}
          ariaLabel={field.title}
          onSave={save}
        />
      );
  }
  return (
    <div className="ch-field">
      <span className="ch-label-row">
        <span className="ch-label">
          {field.title}
          {field.required && <span className="ch-req"> *</span>}
        </span>
        <span className="ch-meta mono">
          {field.key}
          {field.kind === "secret" && " · x-secret"}
          {envTyped && ` · ${t("ch.envRef")}`}
        </span>
      </span>
      {input}
      {bad ? (
        <span className="ch-error">{t("ch.fieldInvalid")}</span>
      ) : (
        (field.description || field.kind === "secret") && (
          <span className="ch-hint">{[field.description, field.kind === "secret" ? t("ch.secretHint") : ""].filter(Boolean).join(" ")}</span>
        )
      )}
    </div>
  );
}

function JsonConfig({ config, onSave }: { config: Config; onSave: (c: Config) => void }) {
  const t = useT();
  const [draft, setDraft] = useState(oneLine(config));
  const [bad, setBad] = useState(false);
  useEffect(() => {
    setDraft(oneLine(config));
    setBad(false);
  }, [config]);
  const save = () => {
    let parsed: unknown = null;
    try {
      parsed = JSON.parse(draft);
    } catch {
      // Not JSON.
    }
    const ok = !!parsed && typeof parsed === "object" && !Array.isArray(parsed);
    setBad(!ok);
    if (ok && JSON.stringify(parsed) !== JSON.stringify(config)) onSave(parsed as Config);
  };
  return (
    <>
      <textarea
        rows={3}
        className={`ch-textarea ${bad ? "invalid" : ""}`}
        aria-label={t("ch.config")}
        spellCheck={false}
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={save}
      />
      {bad ? <span className="ch-error">{t("ch.configInvalid")}</span> : <span className="ch-hint">{t("ch.jsonFallback")}</span>}
    </>
  );
}

export function SchemaConfig({ channel, kind, onSave }: { channel: Channel; kind: ChannelKind | undefined; onSave: (config: Config) => void }) {
  const t = useT();
  const fields = schemaFields(kind?.config_schema);
  const set = (key: string, v: unknown) => {
    const next = { ...channel.config };
    if (v === undefined) delete next[key];
    else next[key] = v;
    onSave(next);
  };
  return (
    <div className="ch-field">
      <span className="ch-label-row">
        <span className="ch-label">{t("ch.config")}</span>
        <span className="ch-meta mono">{t("ch.schemaDriven")}</span>
      </span>
      {fields ? (
        <div className="ch-grid two ch-schema">
          {fields.map((f) => (
            <Field key={f.key} field={f} value={channel.config[f.key]} onChange={(v) => set(f.key, v)} />
          ))}
        </div>
      ) : (
        <JsonConfig config={channel.config} onSave={onSave} />
      )}
    </div>
  );
}
