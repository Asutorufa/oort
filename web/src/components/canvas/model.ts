/**
 * Pure Canvas state derivation, incremental search/replace patching, line-by-line diffing,
 * and prompt formatters. Zero DOM or React dependencies so it runs directly under `node --test`.
 */
import type { CanvasDocumentSummary, RawMessage, ToolCall, ToolResult } from "../../api/types";
import type { LiveStep } from "../../hooks/useSessionStream";

export const RENDER_CANVAS = "render_canvas";

export type CanvasKind = "html" | "svg" | "mermaid" | "markdown";

export interface CanvasPatch {
  search: string;
  replace: string;
}

export interface CanvasVersion {
  version: number;
  callId: string;
  seq: number;
  title: string;
  kind: CanvasKind;
  content: string;
  /** False when derived from server metadata whose source sits outside the loaded message window. */
  contentLoaded: boolean;
  streaming: boolean;
  patched: boolean;
  patchCount: number;
  failedPatches: number;
  /** `render_canvas(path=…)`: the pane shows this workspace file and reloads it on change. */
  live?: CanvasLiveFile;
}

export interface CanvasLiveFile {
  path: string;
  /** Workspace folder alias; absent: the primary one (or a `<root>/` prefix in `path`). */
  root?: string;
}

export interface CanvasDocument {
  id: string;
  title: string;
  kind: CanvasKind;
  versions: CanvasVersion[];
  latestSeq: number;
  streaming: boolean;
}

/** An ad-hoc canvas opened from a Markdown code block or a local workspace file. */
export interface AdhocCanvas {
  source: "codeblock" | "workspace";
  id: string;
  title: string;
  kind: CanvasKind;
  content: string;
  /** Relative path in workspace when `source === "workspace"`. */
  path?: string;
}

export interface DiffLine {
  kind: "same" | "add" | "del";
  oldLine?: number;
  newLine?: number;
  text: string;
}

const VALID_KINDS = new Set<string>(["html", "svg", "mermaid", "markdown"]);

export function asCanvasKind(v: unknown): CanvasKind | null {
  return typeof v === "string" && VALID_KINDS.has(v) ? (v as CanvasKind) : null;
}

export function canvasExtension(kind: CanvasKind): string {
  switch (kind) {
    case "html":
      return "html";
    case "svg":
      return "svg";
    case "mermaid":
      return "mmd";
    case "markdown":
      return "md";
  }
}

export function inferCanvasKindFromPath(path: string): CanvasKind | null {
  const lower = path.toLowerCase();
  if (lower.endsWith(".html") || lower.endsWith(".htm")) return "html";
  if (lower.endsWith(".svg")) return "svg";
  if (lower.endsWith(".md") || lower.endsWith(".markdown")) return "markdown";
  if (lower.endsWith(".mmd") || lower.endsWith(".mermaid")) return "mermaid";
  return null;
}

export function applyPatches(base: string, patches: CanvasPatch[]): { content: string; failedCount: number } {
  let content = base;
  let failedCount = 0;
  for (const p of patches) {
    if (!p.search) continue;
    const idx = content.indexOf(p.search);
    if (idx === -1) {
      failedCount += 1;
      continue;
    }
    content = content.slice(0, idx) + p.replace + content.slice(idx + p.search.length);
  }
  return { content, failedCount };
}

interface ParsedCallArgs {
  id: string;
  title: string;
  kind: CanvasKind | null;
  content: string | null;
  patches: CanvasPatch[];
  live: CanvasLiveFile | null;
}

function parseCanvasArgs(raw: unknown): ParsedCallArgs | null {
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as Record<string, unknown>;
  const id = typeof obj.id === "string" ? obj.id.trim() : "";
  if (!id) return null;
  const title = typeof obj.title === "string" && obj.title.trim() ? obj.title.trim() : id;
  const kind = asCanvasKind(obj.kind);
  const content = typeof obj.content === "string" ? obj.content : null;
  const patches: CanvasPatch[] = [];
  if (Array.isArray(obj.patches)) {
    for (const item of obj.patches) {
      if (!item || typeof item !== "object") continue;
      const rec = item as Record<string, unknown>;
      if (typeof rec.search === "string" && typeof rec.replace === "string" && rec.search.length > 0) {
        patches.push({ search: rec.search, replace: rec.replace });
      }
    }
  }
  const path = typeof obj.path === "string" ? obj.path.trim() : "";
  const root = typeof obj.root === "string" && obj.root.trim() ? obj.root.trim() : undefined;
  const live = path ? { path, ...(root ? { root } : {}) } : null;
  return { id, title, kind: kind ?? (live ? inferCanvasKindFromPath(live.path) : null), content, patches, live };
}

interface CanvasCallEntry {
  call: ToolCall;
  seq: number;
  streaming: boolean;
}

/**
 * Replays all `render_canvas` tool calls from committed session history plus live streaming
 * drafts, grouping by `id` into versioned `CanvasDocument`s (`v1 -> v2 -> ... -> vN`).
 */
function defaultParseDraft(raw: string): unknown {
  try {
    return JSON.parse(raw);
  } catch {
    return null;
  }
}

/**
 * `effectiveUiCall` of `lib/toolCall.ts`, repeated here because this module has no value
 * imports (`node --test` runs it as is): the result's canonical `ui_call`, else the call.
 */
function uiCallOf(call: ToolCall, result?: ToolResult): Pick<ToolCall, "name" | "arguments"> {
  return result?.ui_call ?? { name: call.name, arguments: call.arguments };
}

export function deriveCanvases(
  raw: RawMessage[],
  liveSteps: LiveStep[],
  results: Map<string, ToolResult>,
  parseDraft: (args: string) => unknown = defaultParseDraft,
  serverCanvases?: CanvasDocumentSummary[],
  contentCache?: ReadonlyMap<string, string>,
): CanvasDocument[] {
  const entries: CanvasCallEntry[] = [];
  const seenCallIds = new Set<string>();
  const byId = new Map<string, CanvasDocument>();
  const order: string[] = [];

  if (serverCanvases !== undefined) {
    // Index calls present in the loaded message window so versions already in `raw` resolve
    // locally without an extra round-trip when their full base is available.
    const rawArgsByCall = new Map<string, ParsedCallArgs>();
    for (const msg of raw) {
      if (msg.role !== "assistant") continue;
      for (const p of msg.content) {
        if (p.kind !== "tool_call") continue;
        const res = results.get(p.id);
        const ui = uiCallOf(p, res);
        if (ui.name !== RENDER_CANVAS || res?.is_error) continue;
        const parsed = parseCanvasArgs(ui.arguments);
        if (parsed) rawArgsByCall.set(p.id, parsed);
      }
    }

    for (const summary of serverCanvases) {
      if (summary.versions.length === 0) continue;
      const versions: CanvasVersion[] = [];
      let prev: CanvasVersion | undefined;
      for (const sv of summary.versions) {
        seenCallIds.add(sv.call_id);
        const kind: CanvasKind = asCanvasKind(sv.kind) ?? prev?.kind ?? "html";
        let content = "";
        let contentLoaded = false;

        if (sv.live) {
          contentLoaded = true;
        } else if (contentCache?.has(sv.call_id)) {
          content = contentCache.get(sv.call_id)!;
          contentLoaded = true;
        } else {
          const local = rawArgsByCall.get(sv.call_id);
          if (local && local.content != null) {
            content = local.content;
            contentLoaded = true;
          } else if (local && local.patches.length > 0 && prev && prev.contentLoaded && !prev.live) {
            content = applyPatches(prev.content, local.patches).content;
            contentLoaded = true;
          }
        }

        const version: CanvasVersion = {
          version: sv.version,
          callId: sv.call_id,
          seq: sv.seq,
          title: sv.title,
          kind,
          content,
          contentLoaded,
          streaming: false,
          patched: sv.patched,
          patchCount: sv.patch_count,
          failedPatches: sv.failed_patches,
          ...(sv.live ? { live: sv.live } : {}),
        };
        versions.push(version);
        prev = version;
      }

      const latest = versions[versions.length - 1];
      byId.set(summary.id, {
        id: summary.id,
        title: summary.title,
        kind: asCanvasKind(summary.kind) ?? latest.kind,
        versions,
        latestSeq: summary.latest_seq,
        streaming: false,
      });
      order.push(summary.id);
    }
  } else {
    for (const msg of raw) {
      if (msg.role !== "assistant") continue;
      for (const p of msg.content) {
        if (p.kind !== "tool_call") continue;
        const res = results.get(p.id);
        const ui = uiCallOf(p, res);
        if (ui.name !== RENDER_CANVAS) continue;
        seenCallIds.add(p.id);
        if (res?.is_error) continue;
        entries.push({ call: { id: p.id, ...ui }, seq: msg.seq, streaming: false });
      }
    }
  }

  for (const step of liveSteps) {
    if (step.parts) {
      for (const p of step.parts) {
        if (p.kind !== "tool_call" || seenCallIds.has(p.id)) continue;
        const ui = uiCallOf(p, results.get(p.id));
        if (ui.name !== RENDER_CANVAS) continue;
        seenCallIds.add(p.id);
        entries.push({ call: { id: p.id, ...ui }, seq: step.seq, streaming: false });
      }
      continue;
    }
    for (const draft of step.drafts) {
      if (draft.name !== RENDER_CANVAS || seenCallIds.has(draft.id)) continue;
      seenCallIds.add(draft.id);
      const parsed = parseDraft(draft.args);
      entries.push({
        call: { id: draft.id, name: draft.name, arguments: parsed ?? {} },
        seq: step.seq,
        streaming: true,
      });
    }
  }

  for (const entry of entries) {
    const parsed = parseCanvasArgs(entry.call.arguments);
    if (!parsed) continue;

    let doc = byId.get(parsed.id);
    const prev = doc?.versions[doc.versions.length - 1];
    const kind: CanvasKind = parsed.kind ?? prev?.kind ?? "html";

    let nextContent = "";
    let contentLoaded = true;
    let patched = false;
    let patchCount = 0;
    let failedPatches = 0;

    if (parsed.live && parsed.content == null && parsed.patches.length === 0) {
      // The file is read (and kept current) by the pane; the call carries no source.
      nextContent = "";
    } else if (parsed.patches.length > 0 && parsed.content == null) {
      patched = true;
      patchCount = parsed.patches.length;
      if (prev && !prev.contentLoaded && !prev.live) {
        nextContent = "";
        contentLoaded = false;
      } else {
        const applied = applyPatches(prev?.content ?? "", parsed.patches);
        nextContent = applied.content;
        failedPatches = applied.failedCount;
      }
    } else if (parsed.content != null) {
      nextContent = parsed.content;
    } else if (entry.streaming) {
      // Streaming header arrived before `content` / `patches` characters started.
      nextContent = prev?.content ?? "";
      contentLoaded = prev ? prev.contentLoaded : true;
    } else {
      continue;
    }

    const version: CanvasVersion = {
      version: (doc?.versions.length ?? 0) + 1,
      callId: entry.call.id,
      seq: entry.seq,
      title: parsed.title,
      kind,
      content: nextContent,
      contentLoaded,
      streaming: entry.streaming,
      patched,
      patchCount,
      failedPatches,
      ...(parsed.live && parsed.content == null && parsed.patches.length === 0 ? { live: parsed.live } : {}),
    };

    if (!doc) {
      doc = {
        id: parsed.id,
        title: parsed.title,
        kind,
        versions: [version],
        latestSeq: entry.seq,
        streaming: entry.streaming,
      };
      byId.set(parsed.id, doc);
      order.push(parsed.id);
    } else {
      doc.title = parsed.title;
      doc.kind = kind;
      doc.versions.push(version);
      doc.latestSeq = entry.seq;
      doc.streaming = entry.streaming;
    }
  }

  return order.map((id) => byId.get(id)!);
}

/**
 * Computes a line-by-line diff between two text snapshots using LCS with common prefix/suffix
 * trimming. Falls back to a simple block replacement if the differing middle exceeds the DP cap.
 */
export function computeLineDiff(prevText: string, nextText: string): DiffLine[] {
  const a = prevText === "" ? [] : prevText.split("\n");
  const b = nextText === "" ? [] : nextText.split("\n");

  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start++;

  let endA = a.length - 1;
  let endB = b.length - 1;
  while (endA >= start && endB >= start && a[endA] === b[endB]) {
    endA--;
    endB--;
  }

  const out: DiffLine[] = [];
  for (let i = 0; i < start; i++) {
    out.push({ kind: "same", oldLine: i + 1, newLine: i + 1, text: a[i] });
  }

  const midA = a.slice(start, endA + 1);
  const midB = b.slice(start, endB + 1);
  const m = midA.length;
  const n = midB.length;

  if (m === 0 && n === 0) {
    // identical
  } else if (m * n > 400_000) {
    for (let i = 0; i < m; i++) {
      out.push({ kind: "del", oldLine: start + i + 1, text: midA[i] });
    }
    for (let j = 0; j < n; j++) {
      out.push({ kind: "add", newLine: start + j + 1, text: midB[j] });
    }
  } else {
    const dp = new Uint32Array((m + 1) * (n + 1));
    const stride = n + 1;
    for (let i = m - 1; i >= 0; i--) {
      for (let j = n - 1; j >= 0; j--) {
        if (midA[i] === midB[j]) {
          dp[i * stride + j] = dp[(i + 1) * stride + (j + 1)] + 1;
        } else {
          const down = dp[(i + 1) * stride + j];
          const right = dp[i * stride + (j + 1)];
          dp[i * stride + j] = down >= right ? down : right;
        }
      }
    }
    let i = 0;
    let j = 0;
    while (i < m && j < n) {
      if (midA[i] === midB[j]) {
        out.push({ kind: "same", oldLine: start + i + 1, newLine: start + j + 1, text: midA[i] });
        i++;
        j++;
      } else if (dp[(i + 1) * stride + j] >= dp[i * stride + (j + 1)]) {
        out.push({ kind: "del", oldLine: start + i + 1, text: midA[i] });
        i++;
      } else {
        out.push({ kind: "add", newLine: start + j + 1, text: midB[j] });
        j++;
      }
    }
    while (i < m) {
      out.push({ kind: "del", oldLine: start + i + 1, text: midA[i] });
      i++;
    }
    while (j < n) {
      out.push({ kind: "add", newLine: start + j + 1, text: midB[j] });
      j++;
    }
  }

  for (let i = endA + 1, j = endB + 1; i < a.length && j < b.length; i++, j++) {
    out.push({ kind: "same", oldLine: i + 1, newLine: j + 1, text: a[i] });
  }
  return out;
}

/** Formats a Point-to-Edit element annotation message sent back to the Agent. */
export function formatCanvasAnnotation(
  canvasId: string,
  version: number | null,
  targetSelector: string,
  snippet: string,
  instruction: string,
): string {
  const header = version != null ? `[Canvas Annotation: ${canvasId} (v${version})]` : `[Canvas Annotation: ${canvasId}]`;
  const cleanSnippet = snippet.replace(/\s+/g, " ").trim().slice(0, 180);
  const targetLine = cleanSnippet ? `Target: ${targetSelector} (\`${cleanSnippet}\`)` : `Target: ${targetSelector}`;
  return `${header}\n${targetLine}\nInstruction: ${instruction.trim()}`;
}

/** Formats a quoted passage from a Canvas for the chat composer's quote chips. */
export function formatCanvasQuote(canvasId: string, version: number | null, selectedText: string): string {
  const header = version != null ? `[Canvas: ${canvasId} (v${version})]` : `[Canvas: ${canvasId}]`;
  return `${header}\n${selectedText.trim()}`;
}

/** Formats a text-selection edit suggestion from a Markdown Canvas sent directly to the Agent. */
export function formatCanvasSelectionSuggestion(
  canvasId: string,
  version: number | null,
  selectedText: string,
  instruction: string,
): string {
  const header = version != null ? `[Canvas Edit Suggestion: ${canvasId} (v${version})]` : `[Canvas Edit Suggestion: ${canvasId}]`;
  const quoted = selectedText
    .trim()
    .split("\n")
    .map((line) => `> ${line}`)
    .join("\n");
  return `${header}\nSelected text:\n${quoted}\nInstruction: ${instruction.trim()}`;
}

/** Formats a "Send to Agent to Fix" message from captured iframe console/runtime errors. */
export function formatConsoleFixPrompt(
  canvasId: string,
  version: number | null,
  errors: Array<{ level: string; message: string }>,
): string {
  const header = version != null ? `[Canvas Runtime Error: ${canvasId} (v${version})]` : `[Canvas Runtime Error: ${canvasId}]`;
  const lines = errors.slice(0, 8).map((e) => `- [${e.level}] ${e.message}`);
  return `${header}\nPlease fix the following runtime error(s) in this canvas:\n${lines.join("\n")}`;
}
