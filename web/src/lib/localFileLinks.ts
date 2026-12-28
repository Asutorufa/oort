/** Helpers for recognizing local filesystem links and attachment headers in Markdown. */

export interface LocalFileLink {
  path: string;
  line?: number;
}

const WINDOWS_DRIVE = /^[A-Za-z]:[\\/]/;
const URL_SCHEME = /^[a-z][a-z\d+.-]*:/i;
const OORT_SERVER_PREFIXES = ["/api/", "/s/"];

function parseLineFragment(fragment: string): number | undefined {
  const rest = fragment.replace(/^[Ll]/, "");
  const m = /^(\d+)/.exec(rest);
  if (!m) return undefined;
  const n = Number(m[1]);
  return Number.isInteger(n) && n > 0 ? n : undefined;
}

function stripLineSuffix(raw: string): { path: string; line?: number } {
  const hashAt = raw.indexOf("#");
  if (hashAt >= 0) {
    const line = parseLineFragment(raw.slice(hashAt + 1));
    if (line !== undefined) {
      return { path: raw.slice(0, hashAt), line };
    }
  }
  const m = /:(\d+)(?::\d+)?$/.exec(raw);
  if (m) {
    const base = raw.slice(0, m.index);
    const line = Number(m[1]);
    // Do not confuse a bare Windows drive letter like `C:12` with a path.
    if (base.length > 1 && !/^[A-Za-z]$/.test(base) && Number.isInteger(line) && line > 0) {
      return { path: base, line };
    }
  }
  return { path: raw };
}

function safeDecode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

function hasParentTraversal(path: string): boolean {
  return /(?:^|\/)\.\.(?:\/|$)/.test(path);
}

/**
 * Parses a Markdown `href` that points to a local filesystem file (Unix/Windows absolute path,
 * `file://` URL, or workspace-relative file path), with optional `:line` / `#Lline` suffix.
 * Returns `null` for web URLs, Oort routes (`/api/...`, `/s/...`), anchors, and unsafe paths.
 */
export function parseLocalFileHref(href: string | undefined): LocalFileLink | null {
  if (!href) return null;
  const trimmed = href.trim();
  if (!trimmed || trimmed.startsWith("#") || trimmed.startsWith("//")) return null;

  if (/^file:\/\//i.test(trimmed)) {
    const hashAt = trimmed.indexOf("#");
    const withoutHash = hashAt >= 0 ? trimmed.slice(0, hashAt) : trimmed;
    const fragLine = hashAt >= 0 ? parseLineFragment(trimmed.slice(hashAt + 1)) : undefined;
    // Strip `file://` and optional `localhost` authority.
    let rest = withoutHash.slice("file://".length);
    if (/^localhost\//i.test(rest)) {
      rest = rest.slice("localhost".length);
    }
    if (!rest.startsWith("/")) return null;
    let decoded = safeDecode(rest).replace(/\\/g, "/");
    // `file:///C:/foo` → `C:/foo`
    if (/^\/[A-Za-z]:\//.test(decoded)) {
      decoded = decoded.slice(1);
    }
    const stripped = stripLineSuffix(decoded);
    const path = stripped.path;
    if (!path || path === "/" || hasParentTraversal(path)) return null;
    return { path, line: fragLine ?? stripped.line };
  }

  // Reject web/other schemes while allowing Windows drive paths (`C:/...` or `C:\...`).
  if (URL_SCHEME.test(trimmed) && !WINDOWS_DRIVE.test(trimmed)) return null;

  // Strip query strings on non-URLs? Local paths shouldn't carry `?` query params.
  const qAt = trimmed.indexOf("?");
  const withoutQuery = qAt >= 0 ? trimmed.slice(0, qAt) : trimmed;
  const normalized = safeDecode(withoutQuery).replace(/\\/g, "/");
  const { path, line } = stripLineSuffix(normalized);
  if (!path || path === "/" || hasParentTraversal(path)) return null;

  if (path.startsWith("/")) {
    if (OORT_SERVER_PREFIXES.some((p) => path.startsWith(p))) return null;
    return { path, line };
  }

  if (WINDOWS_DRIVE.test(path)) {
    return { path, line };
  }

  // Workspace-relative file path (e.g. `./src/main.go`, `src/main.go:42`, `Makefile`).
  if (path.startsWith("./") || path.includes("/") || /\.[a-z0-9]{1,10}$/i.test(path)) {
    return { path, line };
  }
  return null;
}

/** Extracts the attachment id from `/api/attachments/<id>(?...)`. */
export function attachmentIdFromHref(href: string): string | null {
  const m = /^\/api\/attachments\/([^/?#]+)/.exec(href);
  return m ? safeDecode(m[1]) : null;
}

/** Extracts a filename from an HTTP `Content-Disposition` header. */
export function parseContentDispositionFilename(header: string | null): string | undefined {
  if (!header) return undefined;
  const star = /filename\*\s*=\s*(?:UTF-8''|utf-8'')([^;\s]+)/i.exec(header);
  if (star?.[1]) {
    const decoded = safeDecode(star[1].replace(/^["']|["']$/g, ""));
    if (decoded) return decoded;
  }
  const plain = /filename\s*=\s*"([^"]+)"|filename\s*=\s*([^;\s]+)/i.exec(header);
  const name = (plain?.[1] ?? plain?.[2])?.trim();
  return name || undefined;
}
