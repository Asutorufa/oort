/** Pure helpers of the project knowledge base UI (#109). */

/** Filenames that usually hold secrets; the server refuses them unless confirmed. */
export function looksLikeSecret(filename: string): boolean {
  const name = (filename.split(/[\\/]/).pop() ?? filename).toLowerCase();
  const ext = name.includes(".") ? name.slice(name.lastIndexOf(".") + 1) : "";
  return (
    name === ".env" ||
    name.startsWith(".env.") ||
    name.endsWith(".env") ||
    ["pem", "key", "p12", "pfx", "jks", "keystore"].includes(ext) ||
    ["id_rsa", "id_ed25519", "id_ecdsa", "id_dsa", ".npmrc", ".pypirc", ".netrc", "credentials.json"].includes(name)
  );
}

/** Splits a snippet into plain and highlighted runs (code-point ranges). */
export function highlightRuns(snippet: string, highlights: [number, number][]): { text: string; hit: boolean }[] {
  const chars = Array.from(snippet);
  const runs: { text: string; hit: boolean }[] = [];
  let at = 0;
  for (const [s, e] of [...highlights].sort((a, b) => a[0] - b[0])) {
    if (s < at || e > chars.length || e <= s) continue;
    if (s > at) runs.push({ text: chars.slice(at, s).join(""), hit: false });
    runs.push({ text: chars.slice(s, e).join(""), hit: true });
    at = e;
  }
  if (at < chars.length) runs.push({ text: chars.slice(at).join(""), hit: false });
  return runs;
}
