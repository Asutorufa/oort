/**
 * A small ANSI SGR parser for live command output (#107): colors, bold, dim, italic and
 * underline become styled segments; other escape sequences (cursor moves, titles) are dropped,
 * and carriage-return overwrites (progress bars) keep only the last write of a line.
 */

export interface AnsiStyle {
  /** CSS color: a palette index as `var(--ansi-N)` or a `#rrggbb` value. */
  fg?: string;
  bg?: string;
  bold?: boolean;
  dim?: boolean;
  italic?: boolean;
  underline?: boolean;
}

export interface AnsiSegment extends AnsiStyle {
  text: string;
}

const palette = (n: number) => `var(--ansi-${n})`;

function cube(n: number): string {
  if (n < 16) return palette(n);
  if (n >= 232) {
    const v = 8 + (n - 232) * 10;
    return rgb(v, v, v);
  }
  const i = n - 16;
  const level = (x: number) => (x === 0 ? 0 : 55 + x * 40);
  return rgb(level(Math.floor(i / 36)), level(Math.floor(i / 6) % 6), level(i % 6));
}

function rgb(r: number, g: number, b: number): string {
  const h = (x: number) => Math.max(0, Math.min(255, x | 0)).toString(16).padStart(2, "0");
  return `#${h(r)}${h(g)}${h(b)}`;
}

function applySgr(style: AnsiStyle, params: number[]): AnsiStyle {
  const s = { ...style };
  if (params.length === 0) params = [0];
  for (let i = 0; i < params.length; i++) {
    const p = params[i];
    if (p === 0) {
      for (const k of Object.keys(s) as (keyof AnsiStyle)[]) delete s[k];
    } else if (p === 1) s.bold = true;
    else if (p === 2) s.dim = true;
    else if (p === 3) s.italic = true;
    else if (p === 4) s.underline = true;
    else if (p === 22) {
      delete s.bold;
      delete s.dim;
    } else if (p === 23) delete s.italic;
    else if (p === 24) delete s.underline;
    else if (p >= 30 && p <= 37) s.fg = palette(p - 30);
    else if (p >= 90 && p <= 97) s.fg = palette(p - 90 + 8);
    else if (p === 39) delete s.fg;
    else if (p >= 40 && p <= 47) s.bg = palette(p - 40);
    else if (p >= 100 && p <= 107) s.bg = palette(p - 100 + 8);
    else if (p === 49) delete s.bg;
    else if (p === 38 || p === 48) {
      const key = p === 38 ? "fg" : "bg";
      if (params[i + 1] === 5 && params[i + 2] !== undefined) {
        s[key] = cube(params[i + 2]);
        i += 2;
      } else if (params[i + 1] === 2 && params[i + 4] !== undefined) {
        s[key] = rgb(params[i + 2], params[i + 3], params[i + 4]);
        i += 4;
      }
    }
  }
  return s;
}

const sameStyle = (a: AnsiStyle, b: AnsiStyle) =>
  a.fg === b.fg && a.bg === b.bg && !!a.bold === !!b.bold && !!a.dim === !!b.dim && !!a.italic === !!b.italic && !!a.underline === !!b.underline;

/** Splits `input` into styled segments. */
export function parseAnsi(input: string): AnsiSegment[] {
  const out: AnsiSegment[] = [];
  let style: AnsiStyle = {};
  // The current line's segments, so `\r` can start it over.
  let line: AnsiSegment[] = [];
  const push = (text: string) => {
    if (!text) return;
    const last = line[line.length - 1];
    if (last && sameStyle(last, style)) last.text += text;
    else line.push({ ...style, text });
  };
  const endLine = (nl: boolean) => {
    for (const seg of line) {
      const prev = out[out.length - 1];
      if (prev && sameStyle(prev, seg)) prev.text += seg.text;
      else out.push(seg);
    }
    line = [];
    if (nl) {
      const prev = out[out.length - 1];
      if (prev && sameStyle(prev, style)) prev.text += "\n";
      else out.push({ ...style, text: "\n" });
    }
  };

  let i = 0;
  let plain = "";
  const flush = () => {
    push(plain);
    plain = "";
  };
  while (i < input.length) {
    const c = input[i];
    if (c === "\x1b") {
      flush();
      const next = input[i + 1];
      if (next === "[") {
        let j = i + 2;
        while (j < input.length && !(input.charCodeAt(j) >= 0x40 && input.charCodeAt(j) <= 0x7e)) j++;
        if (j >= input.length) break; // incomplete sequence at the end of a chunk
        if (input[j] === "m") {
          const raw = input.slice(i + 2, j);
          const params = raw === "" ? [] : raw.split(/[;:]/).map((x) => (x === "" ? 0 : Number(x)));
          if (params.every((n) => Number.isFinite(n))) style = applySgr(style, params);
        }
        i = j + 1;
      } else if (next === "]" || next === "P" || next === "_" || next === "^" || next === "X") {
        let j = i + 2;
        while (j < input.length && input[j] !== "\x07" && !(input[j] === "\x1b" && input[j + 1] === "\\")) j++;
        i = input[j] === "\x07" ? j + 1 : j + 2;
      } else {
        i += next === "(" || next === ")" ? 3 : 2;
      }
      continue;
    }
    if (c === "\r") {
      flush();
      if (input[i + 1] === "\n") {
        i++;
        continue;
      }
      line = [];
      i++;
      continue;
    }
    if (c === "\n") {
      flush();
      endLine(true);
      i++;
      continue;
    }
    if (c === "\b") {
      if (plain) plain = plain.slice(0, -1);
      else {
        const last = line[line.length - 1];
        if (last) last.text = last.text.slice(0, -1);
      }
      i++;
      continue;
    }
    const code = input.charCodeAt(i);
    if (code < 0x20 && c !== "\t") {
      i++;
      continue;
    }
    plain += c;
    i++;
  }
  flush();
  endLine(false);
  return out.filter((s) => s.text.length > 0);
}

/** Text without any escape sequences (for copying). */
export const stripAnsi = (input: string) => parseAnsi(input).map((s) => s.text).join("");
