/**
 * RFC 4180-compatible CSV/TSV parser and self-contained interactive HTML table builder
 * for previewing CSV/TSV deliverables in the Canvas pane.
 */

export interface ParsedTable {
  headers: string[];
  rows: string[][];
  totalRows: number;
  truncated: boolean;
}

const MAX_PREVIEW_ROWS = 1000;

/** Parses CSV or TSV text into rows, honoring quoted fields and escaped `""`. */
export function parseDelimited(text: string, delimiter: "," | "\t" = ","): ParsedTable {
  const input = text.replace(/^\uFEFF/, "");
  const allRows: string[][] = [];
  let row: string[] = [];
  let cell = "";
  let inQuotes = false;

  for (let i = 0; i < input.length; i++) {
    const ch = input[i];
    if (inQuotes) {
      if (ch === '"') {
        if (input[i + 1] === '"') {
          cell += '"';
          i += 1;
        } else {
          inQuotes = false;
        }
      } else {
        cell += ch;
      }
      continue;
    }

    if (ch === '"' && cell.length === 0) {
      inQuotes = true;
    } else if (ch === delimiter) {
      row.push(cell);
      cell = "";
    } else if (ch === "\r" || ch === "\n") {
      if (ch === "\r" && input[i + 1] === "\n") i += 1;
      row.push(cell);
      cell = "";
      if (row.some((c) => c.length > 0)) {
        allRows.push(row);
      }
      row = [];
    } else {
      cell += ch;
    }
  }

  if (cell.length > 0 || row.length > 0) {
    row.push(cell);
    if (row.some((c) => c.length > 0)) {
      allRows.push(row);
    }
  }

  if (allRows.length === 0) {
    return { headers: [], rows: [], totalRows: 0, truncated: false };
  }

  const [rawHeaders, ...dataRows] = allRows;
  const colCount = Math.max(rawHeaders.length, ...dataRows.slice(0, MAX_PREVIEW_ROWS).map((r) => r.length));
  const headers = Array.from({ length: colCount }, (_, i) => rawHeaders[i]?.trim() || `Column ${i + 1}`);
  const truncated = dataRows.length > MAX_PREVIEW_ROWS;
  const rows = dataRows.slice(0, MAX_PREVIEW_ROWS).map((r) =>
    Array.from({ length: colCount }, (_, i) => r[i] ?? ""),
  );

  return { headers, rows, totalRows: dataRows.length, truncated };
}

function escapeHtml(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

function safeJson(v: unknown): string {
  return JSON.stringify(v)
    .replace(/</g, "\\u003c")
    .replace(/>/g, "\\u003e")
    .replace(/&/g, "\\u0026");
}

/** Builds a self-contained, searchable, sortable HTML table preview for Canvas. */
export function buildCsvCanvasHtml(text: string, filename: string, delimiter: "," | "\t" = ","): string {
  const parsed = parseDelimited(text, delimiter);
  const meta = parsed.truncated
    ? `${parsed.rows.length} of ${parsed.totalRows} rows · ${parsed.headers.length} columns`
    : `${parsed.totalRows} rows · ${parsed.headers.length} columns`;

  return `<style>
.csv-app { display: flex; flex-direction: column; height: 100%; gap: 10px; font-size: 13px; }
.csv-top { flex: none; display: flex; align-items: center; justify-content: space-between; gap: 10px; flex-wrap: wrap; }
.csv-meta { font-size: 12px; color: var(--text-muted); font-variant-numeric: tabular-nums; }
.csv-filter { height: 30px; min-width: 180px; padding: 0 10px; border: 1px solid var(--border); border-radius: 8px; background: var(--surface); color: var(--text); font: inherit; font-size: 12.5px; outline: none; }
.csv-filter:focus { border-color: var(--accent); }
.csv-wrap { flex: 1; min-height: 0; overflow: auto; border: 1px solid var(--border); border-radius: 10px; background: var(--bg); }
table { width: 100%; border-collapse: collapse; font-variant-numeric: tabular-nums; }
thead th { position: sticky; top: 0; z-index: 2; background: var(--surface); border-bottom: 1px solid var(--border); padding: 8px 10px; text-align: left; font-weight: 600; font-size: 12px; white-space: nowrap; cursor: pointer; user-select: none; }
thead th:hover { color: var(--accent); }
thead th .dir { margin-left: 4px; opacity: 0.65; font-size: 10px; }
tbody td { padding: 7px 10px; border-bottom: 1px solid var(--border); white-space: pre-wrap; max-width: 360px; word-break: break-word; }
tbody tr:last-child td { border-bottom: 0; }
tbody tr:hover { background: var(--surface); }
.csv-empty { padding: 28px; text-align: center; color: var(--text-muted); }
</style>
<div class="csv-app">
  <div class="csv-top">
    <div class="csv-meta"><strong>${escapeHtml(filename)}</strong> · <span id="csv-count">${escapeHtml(meta)}</span></div>
    <input id="csv-q" class="csv-filter" type="search" placeholder="Filter rows…" aria-label="Filter rows" />
  </div>
  <div class="csv-wrap">
    <table id="csv-tbl"><thead><tr id="csv-head"></tr></thead><tbody id="csv-body"></tbody></table>
    <div id="csv-empty" class="csv-empty" style="display:none">No matching rows</div>
  </div>
</div>
<script>
(function() {
  var HEADERS = ${safeJson(parsed.headers)};
  var ROWS = ${safeJson(parsed.rows)};
  var TOTAL = ${parsed.totalRows};
  var TRUNC = ${parsed.truncated ? "true" : "false"};
  var sortCol = -1, sortAsc = true, query = "";

  var headEl = document.getElementById("csv-head");
  var bodyEl = document.getElementById("csv-body");
  var emptyEl = document.getElementById("csv-empty");
  var countEl = document.getElementById("csv-count");
  var qEl = document.getElementById("csv-q");

  function cmp(a, b) {
    var na = Number(a), nb = Number(b);
    if (a !== "" && b !== "" && !isNaN(na) && !isNaN(nb)) return na - nb;
    return String(a).localeCompare(String(b), undefined, { numeric: true, sensitivity: "base" });
  }

  function renderHead() {
    headEl.innerHTML = "";
    HEADERS.forEach(function(h, idx) {
      var th = document.createElement("th");
      th.textContent = h;
      if (sortCol === idx) {
        var sp = document.createElement("span");
        sp.className = "dir";
        sp.textContent = sortAsc ? "▲" : "▼";
        th.appendChild(sp);
      }
      th.addEventListener("click", function() {
        if (sortCol === idx) sortAsc = !sortAsc;
        else { sortCol = idx; sortAsc = true; }
        render();
      });
      headEl.appendChild(th);
    });
  }

  function render() {
    renderHead();
    var q = query.trim().toLowerCase();
    var list = q
      ? ROWS.filter(function(r) { return r.some(function(c) { return String(c).toLowerCase().indexOf(q) !== -1; }); })
      : ROWS.slice();
    if (sortCol >= 0) {
      list.sort(function(a, b) {
        var d = cmp(a[sortCol], b[sortCol]);
        return sortAsc ? d : -d;
      });
    }
    bodyEl.innerHTML = "";
    var frag = document.createDocumentFragment();
    list.forEach(function(r) {
      var tr = document.createElement("tr");
      r.forEach(function(c) {
        var td = document.createElement("td");
        td.textContent = c;
        tr.appendChild(td);
      });
      frag.appendChild(tr);
    });
    bodyEl.appendChild(frag);
    emptyEl.style.display = list.length === 0 ? "block" : "none";
    var base = TRUNC ? (ROWS.length + " of " + TOTAL) : String(TOTAL);
    countEl.textContent = q
      ? (list.length + " / " + base + " rows · " + HEADERS.length + " columns")
      : (base + " rows · " + HEADERS.length + " columns");
  }

  qEl.addEventListener("input", function() { query = qEl.value; render(); });
  render();
})();
</script>`;
}
