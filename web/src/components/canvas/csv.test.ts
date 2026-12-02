import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { buildCsvCanvasHtml, parseDelimited } from "./csv.ts";

describe("csv canvas helper", () => {
  it("parses quoted CSV fields with embedded commas and escaped quotes", () => {
    const csv = 'name,note,amount\n"Alice, A.","Said ""hi""",120\nBob,plain,45.5\n';
    const parsed = parseDelimited(csv);
    assert.deepEqual(parsed.headers, ["name", "note", "amount"]);
    assert.equal(parsed.totalRows, 2);
    assert.equal(parsed.truncated, false);
    assert.deepEqual(parsed.rows[0], ["Alice, A.", 'Said "hi"', "120"]);
    assert.deepEqual(parsed.rows[1], ["Bob", "plain", "45.5"]);
  });

  it("parses TSV with tab delimiter", () => {
    const tsv = "col1\tcol2\n1\t2\n";
    const parsed = parseDelimited(tsv, "\t");
    assert.deepEqual(parsed.headers, ["col1", "col2"]);
    assert.deepEqual(parsed.rows, [["1", "2"]]);
  });

  it("builds a self-contained HTML table safely escaping script tags", () => {
    const html = buildCsvCanvasHtml("a,b\n</script><script>alert(1)</script>,2", "test.csv");
    assert.ok(html.includes("test.csv"));
    assert.ok(!html.includes("</script><script>alert(1)"));
    assert.ok(html.includes("\\u003c/script\\u003e"));
  });
});
