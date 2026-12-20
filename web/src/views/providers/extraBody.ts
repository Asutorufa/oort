// The provider's `extra_body` JSON, edited both as text (Advanced) and through typed controls.
// Controls only touch their own path, and keep whatever else the person wrote.

export type JsonObject = Record<string, unknown>;

const isObject = (v: unknown): v is JsonObject => !!v && typeof v === "object" && !Array.isArray(v);

/** `null` value: empty text. `error`: text that is not a JSON object. */
export function parseExtraBody(raw: string): { value: JsonObject | null; error: boolean } {
  const trimmed = raw.trim();
  if (!trimmed) return { value: null, error: false };
  try {
    const parsed: unknown = JSON.parse(trimmed);
    return isObject(parsed) ? { value: parsed, error: false } : { value: null, error: true };
  } catch {
    return { value: null, error: true };
  }
}

/** The text for a body; nothing left reads as empty text. */
export const extraBodyText = (body: JsonObject | null): string =>
  body && Object.keys(body).length ? JSON.stringify(body, null, 2) : "";

export function getPath(body: JsonObject | null, path: readonly string[]): unknown {
  let cur: unknown = body;
  for (const key of path) {
    if (!isObject(cur)) return undefined;
    cur = cur[key];
  }
  return cur;
}

/** Sets `path` (`undefined` removes it, and any object left empty along the way). */
export function setPath(body: JsonObject | null, path: readonly string[], value: unknown): JsonObject | null {
  const [key, ...rest] = path;
  const out: JsonObject = { ...body };
  const next = rest.length ? setPath(isObject(out[key]) ? (out[key] as JsonObject) : null, rest, value) : value;
  if (next === undefined || next === null) delete out[key];
  else out[key] = next;
  return Object.keys(out).length ? out : null;
}

/** Applies a change to the body in `text`; text that does not parse is left alone. */
export function editText(text: string, change: (body: JsonObject | null) => JsonObject | null): string {
  const parsed = parseExtraBody(text);
  return parsed.error ? text : extraBodyText(change(parsed.value));
}
