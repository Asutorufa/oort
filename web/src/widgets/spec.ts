/** Reading model-written (and, while streaming, unfinished) widget data without trusting its shape. */

export type Obj = Record<string, unknown>;

export const isObj = (v: unknown): v is Obj => !!v && typeof v === "object" && !Array.isArray(v);

/** The objects of an array that carry all of `keys` (anything else is not ready to be drawn). */
export function list<T>(v: unknown, ...keys: (keyof T & string)[]): T[] {
  if (!Array.isArray(v)) return [];
  return v.filter((x) => isObj(x) && keys.every((k) => x[k] !== undefined)) as T[];
}

export const str = (v: unknown): string => (typeof v === "string" ? v : typeof v === "number" ? String(v) : "");
