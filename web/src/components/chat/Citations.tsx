import { useMemo, useState } from "react";
import type { Citation } from "../../api/types";
import { ChevronRightIcon, ExternalLinkIcon, GlobeIcon, SearchIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { JsonView } from "../common";
import { Collapse } from "../ui";
import type { ServerToolBlock } from "./blocks";
import { citationDomain, citationSubtitle, extractServerToolSources, groupCitationsByDomain } from "./citations";
import { ToolCard } from "./ToolCard";

const PREVIEW_DOMAINS = 3;

function serverToolHint(b: ServerToolBlock): string {
  const inp = (b.input && typeof b.input === "object" ? b.input : {}) as Record<string, unknown>;
  if (typeof inp.query === "string" && inp.query.trim()) return inp.query;
  if (Array.isArray(inp.queries) && inp.queries.length > 0) return String(inp.queries[0]);
  if (typeof inp.url === "string" && inp.url.trim()) return inp.url;
  if (b.action) return b.action;
  return "";
}

export function ServerToolLine({ block }: { block: ServerToolBlock }) {
  const t = useT();
  const hint = serverToolHint(block);
  const state = block.result ? (block.result.is_error ? "error" : "ok") : "running";
  const summary = block.result?.summary;
  const { sources, restInput } = useMemo(() => extractServerToolSources(block.input), [block.input]);
  return (
    <ToolCard
      state={state}
      icon={block.name.includes("search") ? <SearchIcon size={14} /> : <GlobeIcon size={14} />}
      name={block.name}
      // "completed" only repeats the status.
      hint={[hint, summary && summary !== "completed" ? summary : null].filter(Boolean).join(" · ")}
      raw={{ input: block.input, result: block.result ?? null }}
    >
      <div className="tl-body">
        {sources.length > 0 ? (
          <>
            {restInput && (
              <>
                <div className="label">{t("thread.input")}</div>
                <JsonView value={restInput} />
              </>
            )}
            <div className="label">
              {t("thread.citations")} ({sources.length})
            </div>
            <div className="server-tool-sources">
              {sources.map((s) => {
                const domain = citationDomain(s);
                const subtitle = citationSubtitle(s);
                return (
                  <a
                    key={s.url}
                    className="server-tool-source"
                    href={s.url}
                    target="_blank"
                    rel="noreferrer noopener"
                    title={s.snippet || s.title || s.url}
                  >
                    <GlobeIcon size={11} />
                    <span className="citation-domain">{domain}</span>
                    {subtitle && <span className="citation-title">{subtitle}</span>}
                    <ExternalLinkIcon size={10} />
                  </a>
                );
              })}
            </div>
          </>
        ) : (
          <>
            <div className="label">{t("thread.input")}</div>
            <JsonView value={block.input} />
          </>
        )}
        {block.result && (
          <>
            <div className="label">{block.result.is_error ? t("common.error") : t("thread.result")}</div>
            <pre className={block.result.is_error ? "error-text" : ""}>{block.result.summary}</pre>
          </>
        )}
      </div>
    </ToolCard>
  );
}

export function CitationBar({ citations }: { citations: Citation[] }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const groups = useMemo(() => groupCitationsByDomain(citations), [citations]);
  const total = useMemo(() => groups.reduce((n, g) => n + g.items.length, 0), [groups]);
  if (total === 0) return null;
  const preview = groups.slice(0, PREVIEW_DOMAINS);
  const extraDomains = groups.length - preview.length;
  return (
    <div className={`citation-bar ${open ? "open" : ""}`} aria-label={t("thread.citations")}>
      <button type="button" className="citation-toggle" aria-expanded={open} onClick={() => setOpen((v) => !v)}>
        <span className="citation-toggle-chev">
          <ChevronRightIcon size={12} />
        </span>
        <GlobeIcon size={12} />
        <span className="citation-toggle-label">{t("thread.citations")}</span>
        <span className="citation-toggle-count">{total}</span>
        {!open && (
          <span className="citation-preview">
            {preview.map((g) => (
              <span key={g.domain} className="citation-preview-domain">
                {g.domain}
                {g.items.length > 1 && <span className="citation-preview-mult">×{g.items.length}</span>}
              </span>
            ))}
            {extraDomains > 0 && <span className="citation-preview-more">+{extraDomains}</span>}
          </span>
        )}
      </button>
      <Collapse open={open}>
        <div className="citation-pills">
          {groups.flatMap((g) =>
            g.items.map((c) => {
              const subtitle = citationSubtitle(c);
              return (
                <a
                  key={c.url}
                  className="citation-pill"
                  href={c.url}
                  target="_blank"
                  rel="noreferrer noopener"
                  title={c.snippet || c.title || c.url}
                >
                  <GlobeIcon size={11} />
                  <span className="citation-domain">{g.domain}</span>
                  {subtitle && <span className="citation-title">{subtitle}</span>}
                  <ExternalLinkIcon size={10} />
                </a>
              );
            }),
          )}
        </div>
      </Collapse>
    </div>
  );
}
