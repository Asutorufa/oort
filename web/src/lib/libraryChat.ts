import type { LibraryKind } from "../api";
import type { RawMessage, ToolResult } from "../api/types";
import type { LiveStep } from "../hooks/useSessionStream";

export const SAVE_LIBRARY_ITEM = "save_library_item";

export interface ParsedLibrarySaveResult {
  id: string;
  title: string;
  kind?: LibraryKind;
  version?: number;
  updated: boolean;
}

const VALID_KINDS = new Set<string>(["markdown", "html", "svg", "mermaid"]);

const SAVE_RESULT_RE =
  /^(Created|Updated)\s+Library item\s+"((?:[^"\\]|\\.)*)"\s+\(([^)]+)\)\./;

/** Unwraps MCP CallToolResult JSON (`{ content: [{ type: "text", text }] }`) from Codex / ACP bridges. */
function unwrapToolResultText(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed.startsWith("{") && !trimmed.startsWith("[")) return trimmed;
  try {
    const parsed: unknown = JSON.parse(trimmed);
    const blocks = Array.isArray(parsed)
      ? parsed
      : parsed && typeof parsed === "object" && "content" in parsed && Array.isArray(parsed.content)
        ? parsed.content
        : null;
    if (blocks) {
      const texts = blocks
        .filter(
          (b): b is { text: string } =>
            !!b && typeof b === "object" && "text" in b && typeof (b as { text: unknown }).text === "string",
        )
        .map((b) => b.text);
      if (texts.length > 0) return texts.join("\n").trim();
    }
    if (parsed && typeof parsed === "object" && "text" in parsed && typeof (parsed as { text: unknown }).text === "string") {
      return (parsed as { text: string }).text.trim();
    }
  } catch {
    // Plain text that happens to start with `{` or `[`.
  }
  return trimmed;
}

/**
 * Parses the structured summary string returned by `save_library_item` so Chat can
 * render clickable cards and live-refresh the right-side Library pane.
 */
export function parseSaveLibraryToolResult(text: string): ParsedLibrarySaveResult | null {
  const firstLine = unwrapToolResultText(text).split("\n")[0] ?? "";
  const match = SAVE_RESULT_RE.exec(firstLine);
  if (!match) return null;

  const updated = match[1] === "Updated";
  const title = match[2];
  const meta = match[3];

  const idMatch = /(?:^|,\s*)id=([^,\s]+)/.exec(meta);
  if (!idMatch) return null;

  const kindMatch = /(?:^|,\s*)kind=([^,\s]+)/.exec(meta);
  const rawKind = kindMatch?.[1];
  const kind = rawKind && VALID_KINDS.has(rawKind) ? (rawKind as LibraryKind) : undefined;

  const verMatch = /(?:^|,\s*)version=v(\d+)/.exec(meta);
  const version = verMatch ? Number(verMatch[1]) : undefined;

  return { id: idMatch[1], title, kind, version, updated };
}

export interface LibrarySaveEvent {
  callId: string;
  itemId: string;
  title: string;
  kind?: LibraryKind;
  version?: number;
  updated: boolean;
}

/** Collects completed `save_library_item` events from persisted transcript messages and live SSE state. */
export function collectLibrarySaveEvents(
  raw: RawMessage[],
  steps: LiveStep[],
  finishedTools: Record<string, ToolResult> = {},
): LibrarySaveEvent[] {
  const resultsByCall = new Map<string, ToolResult>();
  const callIds: string[] = [];
  const seenCall = new Set<string>();

  const registerCall = (callId: string) => {
    if (!seenCall.has(callId)) {
      seenCall.add(callId);
      callIds.push(callId);
    }
  };

  for (const [callId, tr] of Object.entries(finishedTools)) {
    resultsByCall.set(callId, tr);
  }

  for (const msg of raw) {
    for (const part of msg.content) {
      if (part.kind === "tool_call" && part.name === SAVE_LIBRARY_ITEM) {
        registerCall(part.id);
      } else if (part.kind === "tool_result") {
        resultsByCall.set(part.tool_call_id, part);
      }
    }
  }

  for (const step of steps) {
    for (const d of step.drafts) {
      if (d.name === SAVE_LIBRARY_ITEM) registerCall(d.id);
    }
    for (const part of step.parts ?? []) {
      if (part.kind === "tool_call" && part.name === SAVE_LIBRARY_ITEM) {
        registerCall(part.id);
      } else if (part.kind === "tool_result") {
        resultsByCall.set(part.tool_call_id, part);
      }
    }
  }

  const events: LibrarySaveEvent[] = [];
  for (const callId of callIds) {
    const res = resultsByCall.get(callId);
    if (!res || res.is_error) continue;
    const parsed = parseSaveLibraryToolResult(res.content);
    if (!parsed) continue;
    events.push({
      callId,
      itemId: parsed.id,
      title: parsed.title,
      kind: parsed.kind,
      version: parsed.version,
      updated: parsed.updated,
    });
  }
  return events;
}

export interface LibrarySelectionTarget {
  text: string;
  startLine?: number;
  endLine?: number;
}

function formatLineTag(startLine?: number, endLine?: number): string {
  if (!startLine) return "";
  return endLine && endLine !== startLine ? `, L${startLine}-L${endLine}` : `, L${startLine}`;
}

/** Formats a quoted excerpt from a Library item for insertion into the active chat composer. */
export function formatLibraryQuote(
  title: string,
  version: number,
  selectedText: string,
  range?: { startLine?: number; endLine?: number },
): string {
  const body = selectedText
    .trim()
    .split(/\r?\n/)
    .map((line) => (line.trim() ? `> ${line}` : ">"))
    .join("\n");
  const lines = formatLineTag(range?.startLine, range?.endLine);
  return `> *From Library “${title}” (v${version}${lines})*\n>\n${body}`;
}

/** Formats a selection-based edit suggestion targeting a Library item so the agent patches it directly. */
export function formatLibrarySuggestion(
  id: string,
  title: string,
  version: number,
  selectedText: string,
  note: string,
  range?: { startLine?: number; endLine?: number },
): string {
  const quoted = selectedText
    .trim()
    .split(/\r?\n/)
    .map((line) => (line.trim() ? `> ${line}` : ">"))
    .join("\n");
  const lines = formatLineTag(range?.startLine, range?.endLine);
  return `Regarding Library item "${title}" (id=${id}, v${version}${lines}):\n${quoted}\n\nRequest: ${note.trim()}\n(Please update this item in place using save_library_item with id="${id}".)`;
}

let pendingChatLibraryItemId: string | null = null;

/** Queues a Library item to auto-open in the Chat side pane after navigating to a new or existing chat. */
export function setPendingChatLibraryItem(id: string | null): void {
  pendingChatLibraryItemId = id;
}

export function consumePendingChatLibraryItem(): string | null {
  const next = pendingChatLibraryItemId;
  pendingChatLibraryItemId = null;
  return next;
}
