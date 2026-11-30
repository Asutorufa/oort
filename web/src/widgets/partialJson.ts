/**
 * Reads the beginning of a JSON document that is still being written: open strings, arrays and
 * objects are closed where the text ends. What cannot be trusted yet — a number or literal cut
 * off at the end, a key without its value — is left out.
 */
export function parsePartialJson(text: string): unknown {
  let i = 0;
  const MISSING = Symbol("missing");
  const space = () => {
    while (i < text.length && " \t\r\n".includes(text[i])) i++;
  };

  const string = (): { value: string; closed: boolean } => {
    i++; // opening quote
    let out = "";
    while (i < text.length) {
      const c = text[i];
      if (c === '"') {
        i++;
        return { value: out, closed: true };
      }
      if (c !== "\\") {
        out += c;
        i++;
        continue;
      }
      const e = text[i + 1];
      if (e === undefined) break;
      if (e === "u") {
        const hex = text.slice(i + 2, i + 6);
        if (!/^[0-9a-fA-F]{4}$/.test(hex)) break;
        out += String.fromCharCode(parseInt(hex, 16));
        i += 6;
        continue;
      }
      out += ({ n: "\n", t: "\t", r: "\r", b: "\b", f: "\f" } as Record<string, string>)[e] ?? e;
      i += 2;
    }
    i = text.length;
    return { value: out, closed: false };
  };

  const value = (depth: number): unknown => {
    space();
    const c = text[i];
    if (c === undefined || depth > 40) return MISSING;
    if (c === '"') return string().value;
    if (c === "{") {
      i++;
      const out: Record<string, unknown> = {};
      for (;;) {
        space();
        if (text[i] === ",") {
          i++;
          continue;
        }
        if (text[i] !== '"') break;
        const key = string();
        space();
        if (!key.closed || text[i] !== ":") break;
        i++;
        const v = value(depth + 1);
        if (v === MISSING) break;
        if (key.value !== "__proto__") out[key.value] = v;
      }
      if (text[i] === "}") i++;
      return out;
    }
    if (c === "[") {
      i++;
      const out: unknown[] = [];
      for (;;) {
        space();
        if (text[i] === ",") {
          i++;
          continue;
        }
        if (text[i] === "]" || i >= text.length) break;
        const v = value(depth + 1);
        if (v === MISSING) break;
        out.push(v);
      }
      if (text[i] === "]") i++;
      return out;
    }
    for (const [word, v] of [["true", true], ["false", false], ["null", null]] as const) {
      if (text.startsWith(word, i)) {
        i += word.length;
        return v;
      }
    }
    const m = /-?\d+(\.\d+)?([eE][+-]?\d+)?/y;
    m.lastIndex = i;
    const found = m.exec(text);
    // A number at the very end may still grow ("39" of "3950").
    if (!found || m.lastIndex >= text.length || ".eE+-".includes(text[m.lastIndex])) {
      i = text.length;
      return MISSING;
    }
    i = m.lastIndex;
    return Number(found[0]);
  };

  const out = value(0);
  return out === MISSING ? undefined : out;
}
