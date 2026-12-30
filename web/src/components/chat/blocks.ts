/**
 * An assistant turn as a strictly chronological list of blocks.
 *
 * History and the live stream go through the same function: a step still streaming is first
 * turned into the message it will become (`toMessages`), so a reload cannot reorder, merge or
 * re-group anything.
 */
import type { Citation, ContentPart, ImageAttachment, RawMessage, SessionNotice, ToolCall } from "../../api/types";
import type { LiveStep } from "../../hooks/useSessionStream";
import { lightArguments } from "./draftArguments";
import { parsePartialJson } from "../../widgets/partialJson";

export type BlockStatus = "streaming" | "done";

export interface ThinkingBlock {
  type: "thinking";
  id: string;
  text: string;
  status: BlockStatus;
  durationMs: number | null;
  /** Browser clock, only while streaming. */
  startedAt: number | null;
}

export interface TextBlock {
  type: "text";
  id: string;
  text: string;
  citations: Citation[];
  status: BlockStatus;
}

/** Provider-hosted server tool invocation paired with its optional result. */
export interface ServerToolBlock {
  type: "server_tool";
  id: string;
  name: string;
  action?: string | null;
  input: unknown;
  result?: { summary: string; is_error: boolean };
}

/** Consecutive ordinary tool calls (nothing else between them). */
export interface ToolGroupBlock {
  type: "tool_group";
  id: string;
  calls: ToolCall[];
}

/** Calls shown as their own cards. */
export interface CardBlock {
  type: "subagent" | "ask_user" | "widget" | "canvas" | "library" | "mcp_configured" | "file" | "plan";
  id: string;
  seq: number;
  call: ToolCall;
  /** The arguments are still arriving. */
  streaming?: boolean;
}

/** Images the assistant produced (an ACP agent's image output), consecutive ones together. */
export interface ImagesBlock {
  type: "images";
  id: string;
  images: ImageAttachment[];
}

/** Inline context-compaction marker anchored at the seq boundary where compaction occurred. */
export interface CompactionBlock {
  type: "compaction";
  id: string;
  seq: number;
}

/** A notice of the session, after the message it came up with. */
export interface NoticeBlock {
  type: "notice";
  id: string;
  notice: SessionNotice;
}

export type TurnBlock = ThinkingBlock | TextBlock | ServerToolBlock | ToolGroupBlock | CardBlock | ImagesBlock | CompactionBlock | NoticeBlock;
export type WorkBlock = ThinkingBlock | ToolGroupBlock;

export interface SourceMessage {
  seq: number;
  role: RawMessage["role"];
  content: ContentPart[];
  thinkingMs: number | null;
  /** Set while the message is still streaming. */
  streaming?: { thinking: boolean; startedAt: number | null };
}

const CARDS: Record<string, CardBlock["type"]> = {
  spawn_subagent: "subagent",
  spawn_acp_subagent: "subagent",
  ask_user: "ask_user",
  render_widget: "widget",
  render_canvas: "canvas",
  save_library_item: "library",
  configure_mcp_server: "mcp_configured",
  present_file: "file",
  propose_plan: "plan",
};
/** Shown elsewhere (the plan tracker in the header). */
const HIDDEN = new Set(["update_plan"]);

export const fromRaw = (m: RawMessage): SourceMessage => ({
  seq: m.seq,
  role: m.role,
  content: m.content,
  thinkingMs: m.thinking_ms ?? null,
});

export function fromLive(step: LiveStep): SourceMessage {
  const parts: ContentPart[] = step.parts ?? [
    ...(step.thinking ? [{ kind: "thinking", thinking: step.thinking } as const] : []),
    ...step.serverTools,
    ...(step.text || step.citations.length > 0
      ? [{ kind: "text", text: step.text, citations: step.citations } as const]
      : []),
    // The arguments so far; the committed message replaces them under the same id.
    // A plain call shows only its target until it is committed.
    ...step.drafts.map((d) => ({ kind: "tool_call", id: d.id, name: d.name, arguments: d.light ? lightArguments(d.light) : (parsePartialJson(d.args) ?? {}) }) as ContentPart),
  ];
  return {
    seq: step.seq,
    role: "assistant",
    content: parts,
    thinkingMs: step.thinkingMs,
    streaming: step.parts ? undefined : { thinking: step.thinkingMs == null, startedAt: step.thinkingStartedAt },
  };
}

/**
 * @param shown whether a call that only has a card once it succeeded did so
 *   (`configure_mcp_server`, `present_file`)
 */
export function buildBlocks(
  msgs: SourceMessage[],
  shown: (callId: string) => boolean = () => true,
  compactions?: readonly number[],
  notices: readonly SessionNotice[] = [],
): TurnBlock[] {
  const out: TurnBlock[] = [];
  const serverIndex = new Map<string, number>();
  let cutIdx = 0;
  let noticeIdx = 0;
  const noticesBefore = (seq: number) => {
    for (; noticeIdx < notices.length && notices[noticeIdx].after_seq < seq; noticeIdx++) {
      const notice = notices[noticeIdx];
      out.push({ type: "notice", id: `notice:${notice.id}`, notice });
    }
  };
  for (const m of msgs) {
    noticesBefore(m.seq);
    if (m.role !== "assistant") continue;
    while (compactions && cutIdx < compactions.length && compactions[cutIdx] <= m.seq) {
      const seq = compactions[cutIdx++];
      out.push({ type: "compaction", id: `compacted:${seq}`, seq });
    }
    const count = { thinking: 0, text: 0, server: 0 };
    const blockId = (kind: "thinking" | "text" | "server") => {
      const n = count[kind]++;
      return n === 0 ? `${m.seq}:${kind}` : `${m.seq}:${kind}.${n}`;
    };
    for (const p of m.content) {
      if (p.kind === "thinking") {
        // Signature-only reasoning has nothing to show.
        if (!p.thinking.trim()) continue;
        const live = !!m.streaming?.thinking;
        out.push({
          type: "thinking",
          id: blockId("thinking"),
          text: p.thinking,
          status: live ? "streaming" : "done",
          durationMs: m.thinkingMs,
          startedAt: live ? (m.streaming?.startedAt ?? null) : null,
        });
      } else if (p.kind === "server_tool_use") {
        const idx = out.length;
        const id = p.id || blockId("server");
        serverIndex.set(id, idx);
        out.push({
          type: "server_tool",
          id: `${m.seq}:srv:${id}:${idx}`,
          name: p.name,
          action: p.action,
          input: p.input,
        });
      } else if (p.kind === "server_tool_result") {
        const existingIdx = serverIndex.get(p.tool_use_id);
        if (existingIdx !== undefined && out[existingIdx]?.type === "server_tool") {
          const cur = out[existingIdx] as ServerToolBlock;
          out[existingIdx] = { ...cur, result: { summary: p.summary, is_error: p.is_error } };
        } else {
          out.push({
            type: "server_tool",
            id: `${m.seq}:srvres:${p.tool_use_id}:${out.length}`,
            name: p.name,
            input: {},
            result: { summary: p.summary, is_error: p.is_error },
          });
        }
      } else if (p.kind === "text") {
        // Citations are aggregated at the turn level, so empty text steps should not emit a block.
        if (!p.text.trim()) continue;
        out.push({
          type: "text",
          id: blockId("text"),
          text: p.text,
          citations: p.citations ?? [],
          status: m.streaming ? "streaming" : "done",
        });
      } else if (p.kind === "image") {
        if (p.source.type !== "attachment") continue;
        const last = out[out.length - 1];
        if (last?.type === "images") out[out.length - 1] = { ...last, images: [...last.images, p.source] };
        else out.push({ type: "images", id: `${m.seq}:image:${out.length}`, images: [p.source] });
      } else if (p.kind === "tool_call") {
        if (HIDDEN.has(p.name)) continue;
        // A delivery or library save still running or failed is shown like any other tool call.
        const card =
          (p.name === "present_file" || p.name === "save_library_item") && !shown(p.id)
            ? undefined
            : p.name.startsWith("codex_subagent:")
              ? "subagent"
              : CARDS[p.name];
        if (card) {
          if (card !== "mcp_configured" || shown(p.id)) out.push({ type: card, id: p.id, seq: m.seq, call: p, streaming: !!m.streaming });
          continue;
        }
        const last = out[out.length - 1];
        if (last?.type === "tool_group") out[out.length - 1] = { ...last, calls: [...last.calls, p] };
        else out.push({ type: "tool_group", id: p.id, calls: [p] });
      }
    }
  }
  while (compactions && cutIdx < compactions.length) {
    const seq = compactions[cutIdx++];
    out.push({ type: "compaction", id: `compacted:${seq}`, seq });
  }
  noticesBefore(Infinity);
  return out;
}

export type Segment = { kind: "work"; id: string; items: WorkBlock[] } | { kind: "block"; id: string; block: Exclude<TurnBlock, WorkBlock> };

/** Folds runs of reasoning and tool calls; anything else (above all text) ends a run. */
export function segments(blocks: TurnBlock[]): Segment[] {
  const out: Segment[] = [];
  for (const b of blocks) {
    if (b.type === "thinking" || b.type === "tool_group") {
      const last = out[out.length - 1];
      if (last?.kind === "work") last.items.push(b);
      else out.push({ kind: "work", id: `work:${b.id}`, items: [b] });
    } else out.push({ kind: "block", id: b.id, block: b });
  }
  return out;
}

export type TurnSegment = Segment | { kind: "subagents"; id: string; blocks: CardBlock[] };

/** Runs of subagent cards become one subagent timeline (one header over every run). */
export function groupSubagents(segs: Segment[]): TurnSegment[] {
  const out: TurnSegment[] = [];
  for (const s of segs) {
    if (s.kind === "block" && s.block.type === "subagent") {
      const last = out[out.length - 1];
      if (last?.kind === "subagents") last.blocks.push(s.block);
      else out.push({ kind: "subagents", id: `subagents:${s.id}`, blocks: [s.block] });
    } else out.push(s);
  }
  return out;
}
