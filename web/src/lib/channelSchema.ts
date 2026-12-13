/** Form fields from a channel kind's `config_schema` (#98): no per-platform code. */

export type FieldKind = "text" | "number" | "boolean" | "enum" | "secret";

export interface SchemaField {
  key: string;
  kind: FieldKind;
  title: string;
  description?: string;
  options?: string[];
  default?: unknown;
  required: boolean;
  integer: boolean;
}

type Obj = Record<string, unknown>;
const isObj = (v: unknown): v is Obj => typeof v === "object" && v !== null && !Array.isArray(v);

/** What masked secrets look like on `GET`. */
export const SECRET_MASK = "••••••••";

/** The schema's properties as fields, in order; `null` when it has none (a JSON editor then). */
export function schemaFields(schema: unknown): SchemaField[] | null {
  if (!isObj(schema) || !isObj(schema.properties) || Object.keys(schema.properties).length === 0) return null;
  const required = Array.isArray(schema.required) ? schema.required.map(String) : [];
  return Object.entries(schema.properties).map(([key, p]) => {
    const prop: Obj = isObj(p) ? p : {};
    const type = prop.type;
    const options = Array.isArray(prop.enum) ? prop.enum.map(String) : undefined;
    const kind: FieldKind =
      prop["x-secret"] === true ? "secret" : options ? "enum" : type === "boolean" ? "boolean" : type === "number" || type === "integer" ? "number" : "text";
    return {
      key,
      kind,
      title: typeof prop.title === "string" ? prop.title : key,
      description: typeof prop.description === "string" ? prop.description : undefined,
      options,
      default: prop.default,
      required: required.includes(key),
      integer: type === "integer",
    };
  });
}

/** A field's text as typed back into a value: `undefined` removes it, `null` is not valid. */
export function parseField(field: SchemaField, text: string): unknown {
  const s = text.trim();
  if (s === "") return field.required ? null : undefined;
  if (field.kind !== "number") return field.kind === "secret" ? s : text;
  const n = Number(s);
  if (!Number.isFinite(n) || (field.integer && !Number.isInteger(n))) return null;
  return n;
}

/** `env:NAME`: the value comes from the server's environment. */
export const isEnvRef = (v: unknown) => typeof v === "string" && /^env:[A-Za-z0-9_]+$/.test(v);
