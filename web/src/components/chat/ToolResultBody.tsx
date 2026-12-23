import { useState, type ReactNode } from "react";
import { errorText, sessions } from "../../api";
import type { ImageAttachment, ToolCall, ToolResult } from "../../api/types";
import { BotIcon, FolderOpenIcon, GlobeIcon, HistoryIcon, LayersIcon, MemoryIcon, PencilIcon, SearchIcon, ServerIcon, ToolIcon } from "../../brand/Icons";
import { useI18n } from "../../i18n";
import { shownCall } from "../../lib/toolCall";
import { formatBytes, parseBgRead, readableResult, toolHint, toolKind } from "../../lib/toolSummary";
import { referencesIn, stripReferences } from "../attachments/deliverables";
import { ToolLocations } from "./AcpPhase3Chat";
import { AnsiOutput } from "./AnsiOutput";
import { MessageImages } from "./MessageImages";
import { ToolCard, type ToolStatus } from "./ToolCard";

/** The cache id named in a truncated result's notice (see `oort_agent::output`). */
const cachedId = (content: string) => /(?:Output truncated|JSON output truncated)[^\]]*?id="(out_[0-9a-f]+)"/.exec(content)?.[1];

/** More text than this makes the page sluggish. */
const FULL_OUTPUT_SHOWN = 200_000;

export interface FullOutputState {
  /** The full output once loaded, clipped to what the page can take. */
  content: string | null;
  clipped: boolean;
  id: string | undefined;
  loading: boolean;
  failure: string | null;
  load: () => void;
}

/** A truncated result's cached full output, one click away. */
export function useFullOutput(sessionId: string, result: ToolResult | undefined): FullOutputState {
  const [full, setFull] = useState<string | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const id = result ? cachedId(result.content) : undefined;
  const load = async () => {
    if (!id) return;
    setLoading(true);
    setFailure(null);
    try {
      setFull((await sessions.toolOutput(sessionId, id)).content);
    } catch (e) {
      setFailure(errorText(e));
    } finally {
      setLoading(false);
    }
  };
  return { content: full?.slice(0, FULL_OUTPUT_SHOWN) ?? null, clipped: full != null && full.length > FULL_OUTPUT_SHOWN, id, loading, failure, load: () => void load() };
}

export function FullOutput({ state }: { state: FullOutputState }) {
  const { t, fmt } = useI18n();
  if (!state.failure && !(state.id && state.content == null) && !state.clipped) return null;
  return (
    <div className="tl-foot">
      {state.clipped && <span>{t("thread.fullOutputClipped", { shown: fmt.number(FULL_OUTPUT_SHOWN) })}</span>}
      {state.failure && <span className="error-text">{state.failure}</span>}
      {state.id && state.content == null && (
        <button type="button" className="tl-link" disabled={state.loading} onClick={state.load}>
          {t("thread.showFullOutput")}
        </button>
      )}
    </div>
  );
}

const ICON: Record<ReturnType<typeof toolKind>, (p: { size: number }) => ReactNode> = {
  file: FolderOpenIcon,
  search: SearchIcon,
  web: GlobeIcon,
  task: HistoryIcon,
  memory: MemoryIcon,
  plan: LayersIcon,
  mcp: ServerIcon,
  history: HistoryIcon,
  agent: BotIcon,
  time: HistoryIcon,
  other: ToolIcon,
};

export function toolIcon(name: string): ReactNode {
  if (name === "write_file" || name === "edit_file") return <PencilIcon size={14} />;
  const Icon = ICON[toolKind(name)];
  return <Icon size={14} />;
}

function firstResultLine(content: string | undefined): string {
  if (!content) return "";
  for (const raw of content.split("\n")) {
    const line = raw.trim();
    if (!line || line.startsWith("<oort_attachment>")) continue;
    return line.length > 90 ? `${line.slice(0, 89)}…` : line;
  }
  return "";
}

/** The row's one-line hint for a call (also used by the `×N` batch rows). */
export function callHint(call: ToolCall, result?: ToolResult, compact = false): string {
  const shown = shownCall(call);
  const hint = toolHint(call.name === "call_mcp_tool" ? shown.name : call.name, shown.arguments);
  if (call.name === "read_background_task") {
    const bg = parseBgRead(result?.content);
    if (bg) return compact ? `${bg.task_id} · offset ${bg.offset} → ${bg.next_offset}` : `${bg.task_id} · ${bg.status} · ${bg.offset} → ${bg.next_offset} B`;
  }
  if (!hint && compact) {
    return firstResultLine(result?.content);
  }
  return hint;
}

/** The `×N` row's hint: a run of background reads as the bytes it read in all. */
export function batchHint(calls: ToolCall[], results: (ToolResult | undefined)[]): string {
  const reads = results.map((r) => parseBgRead(r?.content));
  if (calls[0]?.name === "read_background_task" && reads.every(Boolean)) {
    const ids = [...new Set(reads.map((r) => r!.task_id))];
    const bytes = reads.reduce((sum, r) => sum + Math.max(0, r!.next_offset - r!.offset), 0);
    return `${ids.join(", ")} · +${formatBytes(bytes)}`;
  }
  const last = calls.length - 1;
  return callHint(calls[last], results[last]);
}

/** Any tool call without a card of its own: hint in the row, readable result in the panel. */
export function GenericToolCard({
  sessionId,
  call,
  result,
  state,
  awaitingApproval,
  ms,
  writtenBytes,
  liveOutput,
  action,
  compact,
}: {
  sessionId: string;
  call: ToolCall;
  result?: ToolResult;
  state: ToolStatus;
  awaitingApproval?: boolean;
  ms?: number;
  /** Arguments written so far while the model is still writing the call. */
  writtenBytes?: number;
  liveOutput?: string;
  action?: ReactNode;
  compact?: boolean;
}) {
  const { t, fmt } = useI18n();
  const shown = shownCall(call);
  const full = useFullOutput(sessionId, result);
  const content = full.content ?? result?.content ?? "";
  const attachments = result ? referencesIn(result.content) : [];
  // Pictures the model looked at; an MCP image is already listed as a delivered file.
  const delivered = new Set(attachments.map((a) => a.attachment_id));
  const seen = (result?.images ?? []).filter((i): i is ImageAttachment => i.type === "attachment" && !delivered.has(i.attachment_id));
  const bg = call.name === "read_background_task" ? parseBgRead(content) : null;

  let body: ReactNode;
  if (bg) body = bg.output ? <AnsiOutput className="tl-out primary" text={bg.output.replace(/\n+$/, "")} /> : <div className="tl-empty">{t("cmd.noOutput")}</div>;
  else if (!result) body = <div className="tl-empty">{state === "pending" ? t(awaitingApproval ? "cmd.awaiting" : "thread.toolPending") : t("thread.toolRunning")}</div>;
  else {
    const r = readableResult(attachments.length > 0 ? stripReferences(content) : content);
    body = r.text.trim() ? <pre className={`tl-out ${result.is_error ? "error-text" : "primary"} ${r.json ? "json" : ""}`}>{r.text}</pre> : <div className="tl-empty">{t("cmd.noOutput")}</div>;
  }

  return (
    <ToolCard
      state={state}
      icon={toolIcon(call.name)}
      name={shown.name}
      hint={callHint(call, result, compact)}
      meta={ms != null ? fmt.ms(ms) : writtenBytes ? formatBytes(writtenBytes) : undefined}
      liveOutput={liveOutput}
      action={action}
      compact={compact}
      raw={{ input: shown.arguments, result: parseRaw(result?.content) }}
      footer={<FullOutput state={full} />}
    >
      <ToolLocations args={call.arguments} attachments={attachments} />
      {seen.length > 0 && (
        <div className="tool-seen-images">
          <MessageImages images={seen} />
        </div>
      )}
      {body}
    </ToolCard>
  );
}

/** Raw view: a JSON result as JSON (not a string of it), anything else as text. */
function parseRaw(content: string | undefined): unknown {
  if (content == null) return null;
  try {
    return JSON.parse(content);
  } catch {
    return content;
  }
}
