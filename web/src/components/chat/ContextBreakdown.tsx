import { useState } from "react";
import type { ContextBreakdown as Breakdown, ContextCategoryId, NamedTokenUsage } from "../../api/types";
import { ChevronRightIcon } from "../../brand/Icons";
import { useI18n, type Key } from "../../i18n";
import { Collapse } from "../ui";

type RowId = ContextCategoryId | "buffer" | "free";

const LABEL: Record<RowId, Key> = {
  messages: "ctx.messages",
  tool_results: "ctx.toolResults",
  project_instructions: "ctx.projectInstructions",
  system_prompt: "ctx.systemPrompt",
  skills: "ctx.skills",
  builtin_tools: "ctx.builtinTools",
  mcp_tools: "ctx.mcpTools",
  buffer: "ctx.buffer",
  free: "ctx.free",
};

/** Drill-down entries that are not names of a skill, server or tool. */
const ITEM_LABEL: Record<string, Key> = {
  available_skills: "ctx.skillIndex",
  memory_search: "ctx.memories",
  mcp_proxy: "ctx.mcpProxy",
};

function rows(b: Breakdown): { id: RowId; tokens: number; count: number; items: NamedTokenUsage[] }[] {
  const items: Partial<Record<ContextCategoryId, NamedTokenUsage[]>> = {
    project_instructions: b.project_instructions ?? [],
    mcp_tools: b.mcp_servers,
    skills: b.skills,
    tool_results: b.top_tool_results,
  };
  return [
    ...b.categories.map((c) => ({ ...c, items: items[c.id] ?? [] })),
    { id: "buffer" as const, tokens: b.auto_compact_buffer, count: 0, items: [] },
    { id: "free" as const, tokens: b.free_tokens, count: 0, items: [] },
  ];
}

function formatKib(bytes: number): string {
  return `${(bytes / 1024).toFixed(1)} KiB`;
}

function formatTruncatedEntry(raw: string): string {
  const parts = raw.split(":");
  if (parts.length === 3) {
    const orig = Number(parts[1]);
    const inc = Number(parts[2]);
    if (Number.isFinite(orig) && Number.isFinite(inc)) {
      return `${parts[0]} (${formatKib(orig)} → ${formatKib(inc)})`;
    }
  }
  return raw;
}

function formatDedupEntry(raw: string): string {
  const idx = raw.lastIndexOf(":");
  if (idx > 0) {
    return `${raw.slice(0, idx)} (${raw.slice(idx + 1)})`;
  }
  return raw;
}

/** How full the context is, one segment per category, with the compaction threshold marked. */
export function ContextBar({ breakdown: b, threshold, open, onToggle }: { breakdown: Breakdown; threshold: number; open: boolean; onToggle: () => void }) {
  const { t, fmt } = useI18n();
  const total = Math.max(b.context_window, b.used_tokens);
  return (
    <button type="button" className="ctx-meter" aria-expanded={open} aria-label={t("ctx.toggle")} onClick={onToggle}>
      <span className="ctx-track">
        {rows(b)
          .filter((r) => r.id !== "free" && r.tokens > 0)
          .map((r) => (
            <span
              key={r.id}
              className={`ctx-fill ctx-${r.id}`}
              style={{ width: `${(r.tokens / total) * 100}%`, marginLeft: r.id === "buffer" ? "auto" : undefined }}
              title={t("ctx.tooltip", { label: t(LABEL[r.id]), tokens: fmt.number(r.tokens), percent: fmt.percent(r.tokens / b.context_window) })}
            />
          ))}
      </span>
      <i style={{ left: `${Math.min(1, threshold / total) * 100}%` }} />
    </button>
  );
}

/** Tokens and window share per category; MCP servers, skills and tool results expand. */
export function ContextList({ breakdown: b, running }: { breakdown: Breakdown; running: boolean }) {
  const { t, fmt } = useI18n();
  const [expanded, setExpanded] = useState<Partial<Record<RowId, boolean>>>({});
  const share = (n: number) => {
    const ratio = n / b.context_window;
    return n > 0 && ratio < 0.001 ? `<${fmt.percent(0.001)}` : fmt.percent(ratio);
  };
  const delta = b.delta_since_prev_turn;
  return (
    <div className="ctx-breakdown">
      <ul className="ctx-list">
        {rows(b).map((r) => {
          const expandable = r.items.length > 0;
          const isOpen = expandable && !!expanded[r.id];
          const name = (
            <>
              <span className={`ctx-dot ctx-${r.id}`} />
              <span className="ctx-name">{t(LABEL[r.id])}</span>
              {r.count > 0 && <span className="ctx-n">({fmt.number(r.count)})</span>}
              {expandable && (
                <span className="ctx-chevron">
                  <ChevronRightIcon size={11} />
                </span>
              )}
            </>
          );
          return (
            <li key={r.id}>
              <div className="ctx-row">
                {expandable ? (
                  <button type="button" className="ctx-label" aria-expanded={isOpen} onClick={() => setExpanded((e) => ({ ...e, [r.id]: !e[r.id] }))}>
                    {name}
                  </button>
                ) : (
                  <span className="ctx-label">{name}</span>
                )}
                <span title={fmt.number(r.tokens)}>{fmt.compact(r.tokens)}</span>
                <span>{share(r.tokens)}</span>
              </div>
              <Collapse open={isOpen}>
                <ul>
                  {r.items.map((item, i) => {
                    const label = r.id === "skills" && ITEM_LABEL[item.name] ? t(ITEM_LABEL[item.name]) : item.name;
                    return (
                      <li key={`${item.name}:${i}`} className="ctx-row ctx-sub">
                        <span className="ctx-label">
                          <span className="ctx-name" title={label}>
                            {label}
                          </span>
                          {r.id === "mcp_tools" && <span className="ctx-n">({fmt.number(item.count)})</span>}
                        </span>
                        <span title={fmt.number(item.tokens)}>{fmt.compact(item.tokens)}</span>
                        <span>{share(item.tokens)}</span>
                      </li>
                    );
                  })}
                </ul>
              </Collapse>
            </li>
          );
        })}
      </ul>
      {b.project_instructions_meta &&
        ((b.project_instructions_meta.truncated?.length ?? 0) > 0 ||
          (b.project_instructions_meta.deduplicated?.length ?? 0) > 0) && (
          <div className="ctx-inst-notice">
            {b.project_instructions_meta.truncated && b.project_instructions_meta.truncated.length > 0 && (
              <strong>
                {t("ctx.instTruncatedNotice", {
                  items: b.project_instructions_meta.truncated.map(formatTruncatedEntry).join(", "),
                })}
              </strong>
            )}
            <span className="ctx-inst-notice-sub">
              {[
                b.project_instructions_meta.deduplicated && b.project_instructions_meta.deduplicated.length > 0
                  ? t("ctx.instDedupNotice", {
                      items: b.project_instructions_meta.deduplicated.map(formatDedupEntry).join(", "),
                    })
                  : null,
                b.project_instructions_meta.total_bytes != null && b.project_instructions_meta.max_bytes != null
                  ? t("ctx.instTotalBudget", {
                      used: formatKib(b.project_instructions_meta.total_bytes),
                      max: formatKib(b.project_instructions_meta.max_bytes),
                    })
                  : null,
              ]
                .filter(Boolean)
                .join(" · ")}
            </span>
          </div>
        )}
      <div className="ctx-foot">
        <span>{running ? t("ctx.pending") : b.estimated ? t("ctx.estimated") : t("ctx.updated", { when: fmt.relative(b.updated_at) })}</span>
        {delta != null && delta !== 0 && <span title={t("ctx.deltaHint")}>{fmt.number(delta, { signDisplay: "always" })}</span>}
      </div>
    </div>
  );
}
