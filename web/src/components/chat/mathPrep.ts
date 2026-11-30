/**
 * Prepares model output for remark-math (with `singleDollarTextMath: false`) outside code
 * spans and fences:
 * - `\[…\]` → display `$$…$$` on its own lines;
 * - `\(…\)` → inline `$$…$$`;
 * - valid inline `$…$` math spans → inline `$$…$$`, while leaving currency amounts and
 *   prose `$` (`$3,600`, `**$3,676, +0.63%**`, `$3,648.80~$3,703.70`) untouched as plain text.
 *   Promoting `$…$` to `$$…$$` also keeps `\$` inside inline math (`$P = \$100$`) intact,
 *   since micromark-extension-math only avoids closing on single `$` inside `$$…$$`.
 */

/**
 * Fixes CommonMark's strict flanking-delimiter rules for CJK emphasis:
 * - Closing `**` preceded by punctuation/symbol and immediately followed by CJK/alphanumeric
 *   (e.g. `**结论。**白天...` or `**（注）**16:58`) fails to close in CommonMark because
 *   a right-flanking run after punctuation must be followed by whitespace or punctuation.
 * - Opening `**` preceded by CJK/alphanumeric and immediately followed by opening punctuation/symbol
 *   (e.g. `这是**「重点」**` or `走高至**$3,676**`) fails to open for the symmetric reason.
 * Inserting a Unicode hair space (`\u200A`, category `Zs`) satisfies CommonMark whitespace
 * without introducing a visible gap.
 */
function fixCjkEmphasis(t: string): string {
  if (!t.includes("*")) return t;
  return t.replace(
    /(\*{2,3})((?:[^*\n]|\*(?!\*))+?)(\1)/gu,
    (match, delim: string, inner: string, close: string, offset: number, all: string) => {
      if (/^\s|\s$/.test(inner)) return match;
      const before = offset > 0 ? all[offset - 1] : "";
      const after = offset + match.length < all.length ? all[offset + match.length] : "";
      const innerStartsPunct = /^[\p{P}\p{S}]/u.test(inner);
      const innerEndsPunct = /[\p{P}\p{S}]$/u.test(inner);
      const beforeWord = before !== "" && !/[\s\p{P}\p{S}*]/u.test(before);
      const afterWord = after !== "" && !/[\s\p{P}\p{S}*]/u.test(after);
      const pre = beforeWord && innerStartsPunct ? "\u200A" : "";
      const post = innerEndsPunct && afterWord ? "\u200A" : "";
      return `${pre}${delim}${inner}${close}${post}`;
    },
  );
}

function isEscaped(s: string, idx: number): boolean {
  let bs = 0;
  for (let k = idx - 1; k >= 0 && s[k] === "\\"; k--) bs++;
  return bs % 2 === 1;
}

function findCodeFenceEnd(md: string, start: number): number | null {
  const n = md.length;
  let j = start;
  while (j < n && j - start < 3 && md[j] === " ") j++;
  const fenceChar = md[j];
  if (fenceChar !== "`" && fenceChar !== "~") return null;

  let k = j;
  while (k < n && md[k] === fenceChar) k++;
  const fenceLen = k - j;
  if (fenceLen < 3) return null;

  const nl = md.indexOf("\n", k);
  const info = nl === -1 ? md.slice(k) : md.slice(k, nl);
  if (fenceChar === "`" && info.includes("`")) return null;
  if (nl === -1) return n;

  let pos = nl + 1;
  while (pos < n) {
    const lineEnd = md.indexOf("\n", pos);
    const end = lineEnd === -1 ? n : lineEnd;
    let p = pos;
    while (p < end && p - pos < 3 && md[p] === " ") p++;
    let c = p;
    while (c < end && md[c] === fenceChar) c++;
    if (c - p >= fenceLen && /^[ \t]*$/.test(md.slice(c, end))) {
      return lineEnd === -1 ? n : lineEnd + 1;
    }
    pos = lineEnd === -1 ? n : lineEnd + 1;
  }
  return n;
}

function findInlineCodeEnd(md: string, start: number, tickLen: number): number {
  const n = md.length;
  let p = start + tickLen;
  while (p < n) {
    if (md[p] === "\n") {
      let q = p + 1;
      while (q < n && (md[q] === " " || md[q] === "\t")) q++;
      if (q < n && md[q] === "\n") return -1;
    }
    if (md[p] === "`") {
      let q = p;
      while (q < n && md[q] === "`") q++;
      if (q - p === tickLen) return q;
      p = q;
      continue;
    }
    p++;
  }
  return -1;
}

function mapOutsideCode(md: string, fn: (chunk: string) => string): string {
  if (!md.includes("`") && !md.includes("~")) return fn(md);
  const out: string[] = [];
  let textStart = 0;
  let i = 0;
  const n = md.length;
  const flush = (end: number) => {
    if (end > textStart) out.push(fn(md.slice(textStart, end)));
  };

  while (i < n) {
    if (i === 0 || md[i - 1] === "\n") {
      const fenceEnd = findCodeFenceEnd(md, i);
      if (fenceEnd !== null) {
        flush(i);
        out.push(md.slice(i, fenceEnd));
        i = fenceEnd;
        textStart = i;
        continue;
      }
    }

    if (md[i] === "`" && !isEscaped(md, i)) {
      let k = i;
      while (k < n && md[k] === "`") k++;
      const tickLen = k - i;
      const closeEnd = findInlineCodeEnd(md, i, tickLen);
      if (closeEnd !== -1) {
        flush(i);
        out.push(md.slice(i, closeEnd));
        i = closeEnd;
        textStart = i;
        continue;
      }
      i = k;
      continue;
    }

    i++;
  }
  flush(n);
  return out.join("");
}

const PROSE_END_RE = /[,;:~–—(“‘（【「、，。：；/(]/;
const CJK_FULLWIDTH_RE = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\uFF00-\uFFEF]/u;

function isValidInlineDollarMath(inner: string, t: string, closeIdx: number): boolean {
  if (inner.length === 0) return false;
  if (/\s/.test(inner[0]) || /\s/.test(inner[inner.length - 1])) return false;
  // Pandoc tex_math_dollars rule: closing `$` cannot be immediately followed by a digit.
  if (closeIdx + 1 < t.length && /\d/.test(t[closeIdx + 1])) return false;
  if (PROSE_END_RE.test(inner[inner.length - 1])) return false;
  if (inner.includes("**")) return false;
  if (/^\d/.test(inner)) {
    if (/^\d[\d,.]*-$/.test(inner)) return false;
    if (!inner.includes("\\") && CJK_FULLWIDTH_RE.test(inner)) return false;
  }
  return true;
}

function findDoubleDollarEnd(t: string, start: number, seqLen: number): number | "unclosed-block" | -1 {
  const n = t.length;
  const k = start + seqLen;
  const lineStart = t.lastIndexOf("\n", start - 1) + 1;
  const beforeOnLine = t.slice(lineStart, start);
  const lineEnd = t.indexOf("\n", k);
  const afterOnLine = lineEnd === -1 ? t.slice(k) : t.slice(k, lineEnd);

  if (/^[ \t]{0,3}$/.test(beforeOnLine) && !afterOnLine.includes("$")) {
    if (lineEnd === -1) return "unclosed-block";
    let pos = lineEnd + 1;
    while (pos < n) {
      const le = t.indexOf("\n", pos);
      const end = le === -1 ? n : le;
      let p = pos;
      while (p < end && p - pos < 3 && t[p] === " ") p++;
      let c = p;
      while (c < end && t[c] === "$") c++;
      if (c - p >= seqLen && /^[ \t]*$/.test(t.slice(c, end))) return end;
      pos = le === -1 ? n : le + 1;
    }
    return "unclosed-block";
  }

  let p = k;
  while (p < n) {
    if (t[p] === "\n") {
      let q = p + 1;
      while (q < n && (t[q] === " " || t[q] === "\t")) q++;
      if (q < n && t[q] === "\n") return -1;
    }
    if (t[p] === "$") {
      let q = p;
      while (q < n && t[q] === "$") q++;
      if (q - p === seqLen) return q;
      p = q;
      continue;
    }
    p++;
  }
  return -1;
}

function prepText(t: string): string {
  t = fixCjkEmphasis(t);
  if (!t.includes("$") && !t.includes("\\(") && !t.includes("\\[")) return t;

  const out: string[] = [];
  let i = 0;
  const n = t.length;

  while (i < n) {
    if (t[i] === "$" && t[i + 1] === "$" && !isEscaped(t, i)) {
      let k = i;
      while (k < n && t[k] === "$") k++;
      const seqLen = k - i;
      const closeEnd = findDoubleDollarEnd(t, i, seqLen);
      if (closeEnd === "unclosed-block") {
        out.push(t.slice(i));
        break;
      }
      if (closeEnd !== -1) {
        out.push(t.slice(i, closeEnd));
        i = closeEnd;
        continue;
      }
      out.push(t.slice(i, k));
      i = k;
      continue;
    }

    if (t[i] === "\\" && !isEscaped(t, i)) {
      if (t[i + 1] === "[") {
        let p = i + 2;
        let found = -1;
        while (p < n - 1) {
          if (t[p] === "\\" && t[p + 1] === "]" && !isEscaped(t, p)) {
            found = p;
            break;
          }
          p++;
        }
        if (found !== -1) {
          const inner = t.slice(i + 2, found).trim();
          if (inner.length > 0) {
            const needLeadNl = out.length > 0 && !out[out.length - 1].endsWith("\n");
            const needTrailNl = found + 2 < n && t[found + 2] !== "\n";
            out.push(`${needLeadNl ? "\n" : ""}$$\n${inner}\n$$${needTrailNl ? "\n" : ""}`);
            i = found + 2;
            continue;
          }
        }
      } else if (t[i + 1] === "(") {
        let p = i + 2;
        let found = -1;
        while (p < n - 1 && t[p] !== "\n") {
          if (t[p] === "\\" && t[p + 1] === ")" && !isEscaped(t, p)) {
            found = p;
            break;
          }
          p++;
        }
        if (found !== -1) {
          const inner = t.slice(i + 2, found).trim();
          if (inner.length > 0) {
            const safe = inner.endsWith("$") ? `${inner} ` : inner;
            out.push(`$$${safe}$$`);
            i = found + 2;
            continue;
          }
        }
      }
    }

    if (t[i] === "$" && t[i + 1] !== "$" && !isEscaped(t, i)) {
      const canOpen =
        i + 1 < n &&
        !/[\s\n]/.test(t[i + 1]) &&
        (i === 0 || !/[A-Za-z0-9]/.test(t[i - 1]));
      if (canOpen) {
        const lineEnd = t.indexOf("\n", i + 1);
        const end = lineEnd === -1 ? n : lineEnd;
        let p = i + 1;
        let matchEnd = -1;
        while (p < end) {
          if (t[p] === "\\") {
            p += 2;
            continue;
          }
          if (t[p] === "$") {
            if (p + 1 < end && t[p + 1] === "$") break;
            const inner = t.slice(i + 1, p);
            if (isValidInlineDollarMath(inner, t, p)) {
              matchEnd = p;
            }
            break;
          }
          p++;
        }
        if (matchEnd !== -1) {
          out.push(`$$${t.slice(i + 1, matchEnd)}$$`);
          i = matchEnd + 1;
          continue;
        }
      }
    }

    out.push(t[i]);
    i++;
  }
  return out.join("");
}

export function prepareMath(md: string): string {
  if (!md.includes("$") && !md.includes("\\(") && !md.includes("\\[") && !md.includes("*")) return md;
  return mapOutsideCode(md, prepText);
}
