import assert from "node:assert/strict";
import { test } from "node:test";
import { strToU8, zipSync } from "fflate";
import { columnName, decodeXml, formatKind, formatValue, looksLikeHeader, parseRef, readXlsx, sortRows, XlsxError } from "./xlsx.ts";

const NS = 'xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"';
const REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

function book(parts: Record<string, string>): Uint8Array {
  return zipSync(Object.fromEntries(Object.entries(parts).map(([k, v]) => [k, strToU8(v)])));
}

const workbook = (sheets: string, pr = "") => `<?xml version="1.0"?><workbook ${NS}>${pr}<sheets>${sheets}</sheets></workbook>`;

const sample = () =>
  book({
    "[Content_Types].xml": "<Types/>",
    "xl/workbook.xml": workbook(
      '<sheet name="Revenue" sheetId="1" r:id="rId1"/><sheet name="Chart" sheetId="2" r:id="rId2"/><sheet name="Hidden &amp; old" sheetId="3" state="hidden" r:id="rId3"/>',
    ),
    "xl/_rels/workbook.xml.rels": `<Relationships><Relationship Id="rId1" Type="${REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="${REL}/chartsheet" Target="chartsheets/sheet1.xml"/><Relationship Id="rId3" Type="${REL}/worksheet" Target="/xl/worksheets/other.xml"/></Relationships>`,
    "xl/sharedStrings.xml": `<sst ${NS}><si><t>Segment</t></si><si><t>ARR</t></si><si><r><t>Enter</t></r><r><t xml:space="preserve">prise</t></r></si><si><t>東京</t><rPh sb="0" eb="2"><t>トウキョウ</t></rPh></si></sst>`,
    "xl/styles.xml": `<styleSheet ${NS}><numFmts count="1"><numFmt numFmtId="164" formatCode="yyyy/mm/dd"/></numFmts><cellStyleXfs><xf numFmtId="0"/></cellStyleXfs><cellXfs><xf numFmtId="0"/><xf numFmtId="9"/><xf numFmtId="164"/></cellXfs></styleSheet>`,
    "xl/worksheets/sheet1.xml": `<worksheet ${NS}><cols><col min="1" max="1"/></cols><sheetData>
      <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="inlineStr"><is><t>QoQ</t></is></c></row>
      <row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2"><v>1420000</v></c><c r="C2" s="1"><v>0.184</v></c></row>
      <row r="4"><c r="A4" t="s"><v>3</v></c><c r="C4" t="b"><v>1</v></c><c r="D4" s="2"><v>45200</v></c></row>
    </sheetData></worksheet>`,
    "xl/worksheets/other.xml": `<x:worksheet xmlns:x="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><x:sheetData><x:row><x:c t="str"><x:v>a &lt; b</x:v></x:c><x:c><x:v>0.30000000000000004</x:v></x:c></x:row></x:sheetData></x:worksheet>`,
  });

test("reads sheets, shared strings, styles and sparse rows", () => {
  const { sheets } = readXlsx(sample());
  // The chart sheet has no cells and is left out.
  assert.deepEqual(
    sheets.map((s) => [s.name, s.hidden]),
    [
      ["Revenue", false],
      ["Hidden & old", true],
    ],
  );
  const rev = sheets[0];
  assert.equal(rev.firstRow, 1);
  assert.deepEqual(
    rev.rows.map((r) => r.map((c) => c.text)),
    [["Segment", "ARR", "QoQ"], ["Enterprise", "1420000", "18.4%"], [], ["東京", "", "TRUE", "2023-10-01"]],
  );
  assert.equal(rev.rows[1][1].num, 1420000);
  assert.equal(rev.truncated, false);
  // Prefixed namespace, rows and cells without references, entities, float noise.
  assert.deepEqual(
    sheets[1].rows.map((r) => r.map((c) => c.text)),
    [["a < b", "0.3"]],
  );
});

test("cuts rows and columns past the limits", () => {
  const s = readXlsx(sample(), { maxRows: 2, maxCols: 2 }).sheets[0];
  assert.equal(s.truncated, true);
  assert.deepEqual(
    s.rows.map((r) => r.map((c) => c.text)),
    [
      ["Segment", "ARR"],
      ["Enterprise", "1420000"],
    ],
  );
});

test("refuses what is not a workbook, or too much of one", () => {
  assert.throws(() => readXlsx(strToU8("not a zip")), XlsxError);
  assert.throws(() => readXlsx(book({ "word/document.xml": "<w/>" })), XlsxError);
  assert.throws(() => readXlsx(sample(), { maxBytes: 100 }), /too large/);
});

test("uses the 1904 date system when the workbook says so", () => {
  const bytes = book({
    "xl/workbook.xml": workbook('<sheet name="S" sheetId="1" r:id="rId1"/>', '<workbookPr date1904="1"/>'),
    "xl/_rels/workbook.xml.rels": `<Relationships><Relationship Id="rId1" Type="${REL}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>`,
    "xl/styles.xml": `<styleSheet><cellXfs><xf numFmtId="0"/><xf numFmtId="14"/></cellXfs></styleSheet>`,
    "xl/worksheets/sheet1.xml": `<worksheet><sheetData><row r="1"><c r="A1" s="1"><v>0</v></c></row></sheetData></worksheet>`,
  });
  assert.equal(readXlsx(bytes).sheets[0].rows[0][0].text, "1904-01-01");
});

test("cell references and column names", () => {
  assert.deepEqual(parseRef("A1"), [0, 0]);
  assert.deepEqual(parseRef("$AB$12"), [27, 11]);
  assert.equal(parseRef("1A"), null);
  assert.equal(columnName(0), "A");
  assert.equal(columnName(25), "Z");
  assert.equal(columnName(27), "AB");
  assert.equal(columnName(701), "ZZ");
  assert.equal(columnName(702), "AAA");
});

test("number format kinds", () => {
  assert.equal(formatKind("General"), "general");
  assert.equal(formatKind("#,##0.00"), "general");
  assert.equal(formatKind("0.0%"), "percent");
  assert.equal(formatKind('yyyy"年"m"月"d"日"'), "date");
  assert.equal(formatKind("[$-409]mmm-yy"), "date");
  assert.equal(formatKind("h:mm:ss"), "time");
  assert.equal(formatKind("yyyy-mm-dd hh:mm"), "datetime");
  assert.equal(formatKind('0.0"days"'), "general");
  assert.equal(formatKind('[Red]"$"#,##0;-#,##0'), "general");
});

test("formats values", () => {
  assert.equal(formatValue(45200, "date"), "2023-10-01");
  assert.equal(formatValue(45200.5, "datetime"), "2023-10-01 12:00");
  assert.equal(formatValue(0.75, "time"), "18:00");
  assert.equal(formatValue(1, "date"), "1900-01-01");
  assert.equal(formatValue(0.125, "percent"), "12.5%");
  assert.equal(formatValue(-3, "date"), "-3");
  assert.equal(decodeXml("a_x000D_b &#x41;&#66;&unknown;"), "a\rb AB&unknown;");
});

test("header detection and sorting", () => {
  const c = (text: string, num?: number) => ({ text, num });
  const rows = [
    [c("Name"), c("Value")],
    [c("b"), c("10", 10)],
    [c("a"), c("")],
    [c("item 10"), c("2", 2)],
    [c("item 9"), c("-1", -1)],
  ];
  assert.equal(looksLikeHeader(rows), true);
  assert.equal(looksLikeHeader([[c("1", 1), c("x")], [c("y")]]), false);
  assert.equal(looksLikeHeader([[c("only")]]), false);
  const body = rows.slice(1);
  assert.deepEqual(sortRows(body, 1, "asc"), [3, 2, 0, 1]);
  assert.deepEqual(sortRows(body, 1, "desc"), [0, 2, 3, 1]);
  assert.deepEqual(sortRows(body, 0, "asc"), [1, 0, 3, 2]);
});
