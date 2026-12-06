/**
 * `.docx` → HTML for the preview pane. The conversion (mammoth) is loaded only when a document
 * is first previewed; its output is shown in an iframe with an empty `sandbox` (no scripts, no
 * same origin) and a CSP that allows nothing but inline styles and embedded images.
 */

/** Links that may open (in a new tab); anything else loses its `href`. */
const SAFE_HREF = /^(?:https?:|mailto:|#)/i;
/** Images mammoth embeds; no image is fetched from anywhere. */
const SAFE_SRC = /^data:image\/(?:png|jpe?g|gif|webp|bmp);base64,/i;

/**
 * Keeps only links and images that are safe in the sandbox. Mammoth writes double-quoted,
 * escaped attributes, which is all this has to read.
 */
export function sanitizeDocxHtml(html: string): string {
  return html
    .replace(/\s(href|src)="([^"]*)"/gi, (all, name: string, value: string) => {
      const v = value.replace(/&amp;/g, "&").trim();
      if (name.toLowerCase() === "href") return SAFE_HREF.test(v) ? all : "";
      return SAFE_SRC.test(v) ? all : "";
    })
    .replace(/<(script|style|iframe|object|embed)\b[\s\S]*?<\/\1\s*>/gi, "");
}

/**
 * The document for the iframe: one page of paper on the pane's own background. The frame stays
 * see-through only while its color scheme is the app's, so it takes the app's mode.
 */
export function buildDocxSrcdoc(body: string, colorScheme: "light" | "dark"): string {
  const csp = "default-src 'none'; img-src data:; style-src 'unsafe-inline'";
  return `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${csp}"><base target="_blank"><style>
:root{color-scheme:${colorScheme}}
html{background:transparent}
body{margin:0}
/* On a wrapper: a body background would paint the whole (otherwise see-through) frame. */
.page{box-sizing:border-box;width:calc(100% - 32px);max-width:816px;min-height:calc(100vh - 32px);margin:16px auto;padding:clamp(24px,7vw,64px);background:#fff;color:#1f2328;border-radius:6px;box-shadow:0 1px 3px rgba(0,0,0,.12),0 0 0 1px rgba(0,0,0,.06);font:15px/1.6 -apple-system,BlinkMacSystemFont,"Segoe UI","Hiragino Sans","Noto Sans CJK JP","Noto Sans KR",sans-serif;overflow-wrap:anywhere}
@media (max-width:420px){.page{width:auto;margin:0;min-height:100vh;padding:24px 20px;border-radius:0;box-shadow:none}}
h1,h2,h3,h4,h5,h6{line-height:1.3;margin:1.4em 0 .5em}
h1{font-size:1.75em}h2{font-size:1.4em}h3{font-size:1.2em}
p{margin:0 0 .75em}
img{max-width:100%;height:auto}
table{border-collapse:collapse;margin:0 0 1em;max-width:100%}
td,th{border:1px solid #d0d7de;padding:4px 8px;vertical-align:top}
th{background:#f6f8fa}
a{color:#0969da}
blockquote{margin:0 0 1em;padding-left:1em;border-left:3px solid #d0d7de;color:#57606a}
ul,ol{padding-left:1.6em;margin:0 0 .75em}
</style></head><body><main class="page">${body}</main></body></html>`;
}

export interface DocxResult {
  html: string;
  /** Mammoth's notes on what it could not convert. */
  warnings: string[];
}

type Mammoth = typeof import("mammoth");
let mammoth: Promise<Mammoth> | null = null;

/** The browser build: the package's main entry wants Node's `fs` and `path`. */
const loadMammoth = () =>
  (mammoth ??= import("mammoth/mammoth.browser.min.js")
    // A UMD bundle: the API is the default export, or the module itself.
    .then((m) => (m.default ?? m) as Mammoth)
    .catch((e) => {
      // Let the next preview try again (the chunk may have failed to download).
      mammoth = null;
      throw e;
    }));

export async function convertDocx(arrayBuffer: ArrayBuffer): Promise<DocxResult> {
  const { convertToHtml } = await loadMammoth();
  const result = await convertToHtml({ arrayBuffer }, { externalFileAccess: false });
  return {
    html: sanitizeDocxHtml(result.value),
    // Styles without a mapping still come through as plain paragraphs and runs.
    warnings: result.messages.map((m) => m.message).filter((m) => !/^Unrecognised (?:paragraph|run|table|numbering) style/.test(m)),
  };
}
