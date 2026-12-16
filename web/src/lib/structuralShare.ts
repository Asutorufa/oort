function isPlainObject(value: unknown): value is Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const proto = Object.getPrototypeOf(value);
  return proto === Object.prototype || proto === null;
}

/**
 * Structural sharing for JSON-like API payloads: returns `prev` (preserving reference identity)
 * when `prev` and `next` are deeply equal, and reuses unchanged child references inside arrays
 * and plain objects so periodic polling does not trigger unnecessary React re-renders.
 */
export function reuseUnchanged<T>(prev: T, next: T): T {
  if (Object.is(prev, next)) return prev;

  if (Array.isArray(prev) && Array.isArray(next)) {
    let allSame = prev.length === next.length;
    const out = new Array<unknown>(next.length);
    for (let i = 0; i < next.length; i += 1) {
      const item = i < prev.length ? reuseUnchanged(prev[i], next[i]) : next[i];
      out[i] = item;
      if (allSame && !Object.is(item, prev[i])) allSame = false;
    }
    return (allSame ? prev : out) as unknown as T;
  }

  if (isPlainObject(prev) && isPlainObject(next)) {
    const prevKeys = Object.keys(prev);
    const nextKeys = Object.keys(next);
    let allSame = prevKeys.length === nextKeys.length;
    const out: Record<string, unknown> = {};
    for (const key of nextKeys) {
      const hasPrev = Object.prototype.hasOwnProperty.call(prev, key);
      const val = hasPrev ? reuseUnchanged(prev[key], next[key]) : next[key];
      out[key] = val;
      if (allSame && (!hasPrev || !Object.is(val, prev[key]))) allSame = false;
    }
    return (allSame ? prev : out) as unknown as T;
  }

  return next;
}
