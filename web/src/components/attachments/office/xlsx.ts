/**
 * A small read-only `.xlsx` reader for the preview pane: sheet names, cell values as shown
 * text (numbers, dates and percentages formatted roughly like Excel would), and nothing else —
 * no formulas, styles or charts. It runs in the page and in `node --test`, so it reads the XML
 * with plain string scanning instead of `DOMParser`.
 */
import { unzipSync, type UnzipFileInfo } from "fflate";

export interface Cell {
  /** What the cell shows. */
  text: string;
  /** Its number, when it is one (dates included), for sorting. */
  num?: number;
}

export interface Sheet {
  name: string;
  hidden: boolean;
  /** Dense rows, from row 1 (or the first used one) on; trailing empty cells are cut. */
  rows: Cell[][];
  /** Spreadsheet row number of `rows[0]`. */
  firstRow: number;
  /** Rows or columns past the limits were left out. */
  truncated: boolean;
}

export interface Workbook {
  sheets: Sheet[];
}

export interface XlsxLimits {
  maxRows: number;
  maxCols: number;
  /** Uncompressed bytes of all the parts read together (a guard against ZIP bombs). */
  maxBytes: number;
}

export const DEFAULT_LIMITS: XlsxLimits = { maxRows: 2000, maxCols: 64, maxBytes: 128 * 1024 * 1024 };

export class XlsxError extends Error {}

// ---------- XML scanning ----------

/** `a:b` and `b` alike: some writers prefix the spreadsheet namespace. */
const tag = (name: string) => `(?:[\\w.-]+:)?${name}`;

/** Every `<name …/>` or `<name …>…</name>` in `xml`: `[attributes, inner]`. */
function elements(xml: string, name: string): Array<[string, string]> {
  const re = new RegExp(`<${tag(name)}(?=[\\s/>])([^>]*?)(?:/>|>([\\s\\S]*?)</${tag(name)}\\s*>)`, "g");
  const out: Array<[string, string]> = [];
  for (const m of xml.matchAll(re)) out.push([m[1], m[2] ?? ""]);
  return out;
}

/** The first element's inner text, or `null`. */
function inner(xml: string, name: string): string | null {
  const re = new RegExp(`<${tag(name)}(?=[\\s/>])[^>]*?(?:/>|>([\\s\\S]*?)</${tag(name)}\\s*>)`);
  const m = re.exec(xml);
  return m ? (m[1] ?? "") : null;
}

/** Attributes by local name (`r:id` is `id`). */
function attrs(source: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const m of source.matchAll(/([\w.-]+(?::[\w.-]+)?)\s*=\s*(?:"([^"]*)"|'([^']*)')/g)) {
    const key = m[1].includes(":") ? m[1].slice(m[1].indexOf(":") + 1) : m[1];
    // The unprefixed one wins: `r:id` must not overwrite an `id`.
    if (!(key in out) || !m[1].includes(":")) out[key] = decodeXml(m[2] ?? m[3] ?? "");
  }
  return out;
}

const ENTITIES: Record<string, string> = { lt: "<", gt: ">", amp: "&", quot: '"', apos: "'" };

export function decodeXml(s: string): string {
  return (
    s
      .replace(/&(#x[0-9a-f]+|#\d+|\w+);/gi, (all, e: string) => {
        if (e[0] === "#") {
          const code = e[1] === "x" || e[1] === "X" ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10);
          return Number.isFinite(code) && code <= 0x10ffff ? String.fromCodePoint(code) : all;
        }
        return ENTITIES[e] ?? all;
      })
      // OOXML's own escape for characters XML cannot hold (`_x000D_`).
      .replace(/_x([0-9a-f]{4})_/gi, (_, hex: string) => String.fromCharCode(parseInt(hex, 16)))
  );
}

/** Text of a string item (`<si>`, `<is>`): its runs, without phonetic guides (`<rPh>`). */
function richText(xml: string): string {
  const plain = xml.replace(new RegExp(`<${tag("rPh")}[\\s>][\\s\\S]*?</${tag("rPh")}>`, "g"), "");
  return elements(plain, "t")
    .map(([, t]) => decodeXml(t))
    .join("");
}

// ---------- cells ----------

/** `"AB12"` → `[27, 11]` (zero-based column, zero-based row); `null` if it is not a reference. */
export function parseRef(ref: string): [number, number] | null {
  const m = /^\$?([A-Z]{1,3})\$?(\d+)$/i.exec(ref);
  if (!m) return null;
  let col = 0;
  for (const ch of m[1].toUpperCase()) col = col * 26 + (ch.charCodeAt(0) - 64);
  return [col - 1, Number(m[2]) - 1];
}

/** Zero-based column → `"A"`, `"AB"`. */
export function columnName(index: number): string {
  let n = index + 1;
  let s = "";
  while (n > 0) {
    const r = (n - 1) % 26;
    s = String.fromCharCode(65 + r) + s;
    n = Math.floor((n - 1) / 26);
  }
  return s;
}

// ---------- number formats ----------

type FormatKind = "general" | "date" | "datetime" | "time" | "percent";

const BUILTIN_FORMATS: Record<number, FormatKind> = {
  9: "percent",
  10: "percent",
  14: "date",
  15: "date",
  16: "date",
  17: "date",
  18: "time",
  19: "time",
  20: "time",
  21: "time",
  22: "datetime",
  45: "time",
  46: "time",
  47: "time",
};

/** What a custom format code shows, judged by its date and time tokens. */
export function formatKind(code: string): FormatKind {
  // Quoted text, escapes, colors and conditions say nothing about the kind.
  const bare = code
    .split(";")[0]
    .replace(/"[^"]*"/g, "")
    .replace(/\\./g, "")
    .replace(/\[[^\]]*\]/g, "")
    .toLowerCase();
  if (bare === "general") return "general";
  if (bare.includes("%")) return "percent";
  const dayOrYear = /[dy]/.test(bare);
  const time = /h|s|am\/pm|a\/p/.test(bare);
  if (dayOrYear && time) return "datetime";
  if (dayOrYear) return "date";
  if (time) return "time";
  // `m` without hours or seconds next to it is a month (`mmm`, `mm`).
  if (/m/.test(bare) && !/[0#?]/.test(bare)) return "date";
  return "general";
}

const pad = (n: number, w = 2) => String(n).padStart(w, "0");

/** Days since the workbook's epoch → its date and time, in UTC to stay clear of time zones. */
export function serialToDate(serial: number, date1904 = false): Date {
  // 1900 system: day 1 is 1900-01-01 and Excel counts a 1900-02-29 that never was, so from
  // day 61 on the epoch is 1899-12-30; before it, 1899-12-31.
  const epoch = date1904 ? Date.UTC(1904, 0, 1) : serial < 61 ? Date.UTC(1899, 11, 31) : Date.UTC(1899, 11, 30);
  return new Date(epoch + Math.round(serial * 86400) * 1000);
}

function formatDate(serial: number, kind: FormatKind, date1904: boolean): string {
  const d = serialToDate(serial, date1904);
  const date = `${d.getUTCFullYear()}-${pad(d.getUTCMonth() + 1)}-${pad(d.getUTCDate())}`;
  const time = `${pad(d.getUTCHours())}:${pad(d.getUTCMinutes())}${d.getUTCSeconds() ? `:${pad(d.getUTCSeconds())}` : ""}`;
  if (kind === "time") return time;
  if (kind === "datetime") return `${date} ${time}`;
  return date;
}

/** A plain number without float noise (`0.1 + 0.2` shows as `0.3`). */
export function formatNumber(n: number): string {
  if (!Number.isFinite(n)) return String(n);
  if (Number.isInteger(n)) return String(n);
  return String(Number(n.toPrecision(15)));
}

export function formatValue(n: number, kind: FormatKind, date1904 = false): string {
  switch (kind) {
    case "percent":
      return `${formatNumber(Number((n * 100).toPrecision(15)))}%`;
    case "date":
    case "datetime":
    case "time":
      // Negative or absurd serials are not dates Excel would show either.
      return n >= 0 && n < 2958466 ? formatDate(n, kind, date1904) : formatNumber(n);
    default:
      return formatNumber(n);
  }
}

// ---------- parts ----------

/** Kind of each cell style (`s` attribute), from `xl/styles.xml`. */
function readStyles(xml: string | undefined): FormatKind[] {
  if (!xml) return [];
  const custom = new Map<number, string>();
  for (const [a] of elements(inner(xml, "numFmts") ?? "", "numFmt")) {
    const { numFmtId, formatCode } = attrs(a);
    if (numFmtId) custom.set(Number(numFmtId), formatCode ?? "");
  }
  return elements(inner(xml, "cellXfs") ?? "", "xf").map(([a]) => {
    const id = Number(attrs(a).numFmtId ?? 0);
    const code = custom.get(id);
    return code !== undefined ? formatKind(code) : (BUILTIN_FORMATS[id] ?? "general");
  });
}

/** `Target` of a relationship, resolved against the part that owns it (`xl/`). */
function resolveTarget(target: string, base: string): string {
  const parts = target.startsWith("/") ? [] : base.split("/").filter(Boolean);
  for (const seg of target.replace(/^\//, "").split("/")) {
    if (seg === "..") parts.pop();
    else if (seg && seg !== ".") parts.push(seg);
  }
  return parts.join("/");
}

interface SheetRef {
  name: string;
  hidden: boolean;
  path: string;
}

function readSheetRefs(workbook: string, rels: string | undefined): SheetRef[] {
  const targets = new Map<string, { target: string; type: string }>();
  for (const [a] of elements(rels ?? "", "Relationship")) {
    const { Id, Target, Type } = attrs(a);
    if (Id && Target) targets.set(Id, { target: Target, type: Type ?? "" });
  }
  const out: SheetRef[] = [];
  elements(inner(workbook, "sheets") ?? "", "sheet").forEach(([a], i) => {
    const at = attrs(a);
    const rel = at.id ? targets.get(at.id) : undefined;
    // Chart sheets and macro sheets have no cells to show.
    if (rel && rel.type && !rel.type.endsWith("/worksheet")) return;
    const path = rel ? resolveTarget(rel.target, "xl") : `xl/worksheets/sheet${i + 1}.xml`;
    out.push({ name: at.name ?? `Sheet${i + 1}`, hidden: at.state === "hidden" || at.state === "veryHidden", path });
  });
  return out;
}

interface Context {
  strings: string[];
  styles: FormatKind[];
  date1904: boolean;
  limits: XlsxLimits;
}

function cellOf(a: Record<string, string>, body: string, ctx: Context): Cell | null {
  const type = a.t ?? "n";
  if (type === "inlineStr") {
    const is = inner(body, "is");
    return is === null ? null : { text: richText(is) };
  }
  const raw = inner(body, "v");
  if (raw === null) return null;
  const v = decodeXml(raw);
  switch (type) {
    case "s":
      return { text: ctx.strings[Number(v)] ?? "" };
    case "b":
      return { text: v === "1" ? "TRUE" : "FALSE" };
    case "str":
    case "e":
      return { text: v };
    case "d":
      // ISO 8601 dates (strict OOXML); shown as written.
      return { text: v.replace("T", " ").replace(/Z$/, "") };
    default: {
      const n = Number(v);
      if (v === "" || !Number.isFinite(n)) return { text: v };
      const kind = ctx.styles[Number(a.s ?? 0)] ?? "general";
      return { text: formatValue(n, kind, ctx.date1904), num: n };
    }
  }
}

function readSheet(xml: string, ref: SheetRef, ctx: Context): Sheet {
  const { maxRows, maxCols } = ctx.limits;
  const data = inner(xml, "sheetData") ?? "";
  const byRow = new Map<number, Cell[]>();
  let truncated = false;
  let next = 0;
  let minRow = Infinity;
  let maxRow = -1;
  for (const [rowAttrs, rowBody] of elements(data, "row")) {
    const r = Number(attrs(rowAttrs).r);
    const rowIndex = Number.isInteger(r) && r > 0 ? r - 1 : next;
    next = rowIndex + 1;
    if (rowIndex >= maxRows) {
      truncated = true;
      break;
    }
    const cells: Cell[] = [];
    let col = 0;
    for (const [cellAttrs, cellBody] of elements(rowBody, "c")) {
      const a = attrs(cellAttrs);
      const at = a.r ? parseRef(a.r) : null;
      const c = at ? at[0] : col;
      col = c + 1;
      if (c >= maxCols) {
        truncated = true;
        continue;
      }
      const cell = cellOf(a, cellBody, ctx);
      if (cell && cell.text !== "") cells[c] = cell;
    }
    if (cells.length === 0) continue;
    byRow.set(rowIndex, cells);
    minRow = Math.min(minRow, rowIndex);
    maxRow = Math.max(maxRow, rowIndex);
  }
  const rows: Cell[][] = [];
  if (maxRow >= 0) {
    for (let r = minRow; r <= maxRow; r++) {
      const cells = byRow.get(r) ?? [];
      rows.push(Array.from({ length: cells.length }, (_, i) => cells[i] ?? { text: "" }));
    }
  }
  return { name: ref.name, hidden: ref.hidden, rows, firstRow: maxRow >= 0 ? minRow + 1 : 1, truncated };
}

const utf8 = new TextDecoder();

/** Reads a workbook. Throws `XlsxError` when it is not one or is too large to read. */
export function readXlsx(bytes: Uint8Array, limits: Partial<XlsxLimits> = {}): Workbook {
  const lim = { ...DEFAULT_LIMITS, ...limits };
  let total = 0;
  let tooLarge = false;
  const wanted = (f: UnzipFileInfo) => {
    const keep = f.name === "xl/workbook.xml" || f.name === "xl/sharedStrings.xml" || f.name === "xl/styles.xml" || f.name.startsWith("xl/_rels/") || f.name.startsWith("xl/worksheets/");
    if (!keep) return false;
    total += f.originalSize;
    if (total > lim.maxBytes) tooLarge = true;
    return !tooLarge;
  };
  let files: Record<string, Uint8Array>;
  try {
    files = unzipSync(bytes, { filter: wanted });
  } catch (e) {
    throw new XlsxError(`not a readable workbook: ${e instanceof Error ? e.message : String(e)}`);
  }
  if (tooLarge) throw new XlsxError("workbook is too large to preview");
  const text = (name: string) => (files[name] ? utf8.decode(files[name]) : undefined);
  const workbook = text("xl/workbook.xml");
  if (!workbook) throw new XlsxError("not a workbook: xl/workbook.xml is missing");
  const pr = elements(workbook, "workbookPr")[0];
  const date1904 = pr ? ["1", "true"].includes(attrs(pr[0]).date1904 ?? "") : false;
  const shared = text("xl/sharedStrings.xml");
  const ctx: Context = {
    strings: shared ? elements(shared, "si").map(([, si]) => richText(si)) : [],
    styles: readStyles(text("xl/styles.xml")),
    date1904,
    limits: lim,
  };
  const sheets = readSheetRefs(workbook, text("xl/_rels/workbook.xml.rels")).map((ref) => {
    const xml = text(ref.path);
    return xml ? readSheet(xml, ref, ctx) : { name: ref.name, hidden: ref.hidden, rows: [], firstRow: 1, truncated: false };
  });
  return { sheets };
}

// ---------- table helpers ----------

/** Whether the first row reads as column titles: all text, at least one of them, and data below. */
export function looksLikeHeader(rows: Cell[][]): boolean {
  if (rows.length < 2) return false;
  const first = rows[0];
  const filled = first.filter((c) => c.text !== "");
  return filled.length > 0 && filled.every((c) => c.num === undefined) && filled.length >= Math.ceil(first.length / 2);
}

export type SortDir = "asc" | "desc";

/** Indices of `rows` ordered by column `col`; empty cells stay last either way. */
export function sortRows(rows: Cell[][], col: number, dir: SortDir): number[] {
  const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });
  const sign = dir === "asc" ? 1 : -1;
  return rows
    .map((_, i) => i)
    .sort((x, y) => {
      const a = rows[x][col];
      const b = rows[y][col];
      const ae = !a || a.text === "";
      const be = !b || b.text === "";
      if (ae || be) return ae === be ? x - y : ae ? 1 : -1;
      let d: number;
      if (a.num !== undefined && b.num !== undefined) d = a.num - b.num;
      else if (a.num !== undefined) d = -1;
      else if (b.num !== undefined) d = 1;
      else d = collator.compare(a.text, b.text);
      return d === 0 ? x - y : d * sign;
    });
}
