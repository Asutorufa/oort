import { useRef, useState } from "react";
import { sessions as sessionsApi } from "../../api";
import type { ContextMentionMeta, ContextProvider, ResolvedContext } from "../../api/types";
import { XIcon } from "../../brand/Icons";
import { useHoverCard } from "../../hooks/useHoverCard";
import { useI18n } from "../../i18n";
import { Popover } from "../ui";
import { fetchedDate } from "./attachedContext";

const PREVIEW_CHARS = 1200;

/**
 * A plugin context mention (`@gh:pr/248`, #252) waiting in the Composer: provider, title and
 * estimated size; hovering it fetches the snapshot that the message would carry.
 */
export function ContextMentionChip({
  mention,
  sessionId,
  provider,
  meta,
  onRemove,
}: {
  mention: string;
  sessionId?: string;
  provider?: ContextProvider;
  meta?: ContextMentionMeta;
  onRemove: () => void;
}) {
  const { t, fmt } = useI18n();
  const chip = useRef<HTMLSpanElement>(null);
  const card = useHoverCard();
  const [preview, setPreview] = useState<{ data?: ResolvedContext; error?: string } | null>(null);
  const asked = useRef(false);
  const prefix = provider?.prefix ?? meta?.prefix;
  const ref = prefix ? mention.slice(prefix.length + 1) : mention;
  const title = preview?.data?.title ?? meta?.title ?? ref;
  const label = provider?.label ?? meta?.label ?? prefix ?? "";
  const icon = meta?.icon ?? provider?.icon;
  const tokens = preview?.data?.token_estimate ?? meta?.token_estimate;

  const show = () => {
    card.show();
    if (asked.current || !sessionId) return;
    asked.current = true;
    sessionsApi
      .resolveContext(sessionId, mention)
      .then((data) => setPreview({ data }))
      .catch((e: unknown) => setPreview({ error: e instanceof Error ? e.message : String(e) }));
  };

  return (
    <span
      ref={chip}
      className="attached-chip context-mention"
      title={`@${mention}`}
      onMouseEnter={show}
      onMouseLeave={card.hide}
      onFocus={show}
      onBlur={card.hide}
    >
      {icon && <span className="mention-ctx-icon">{icon}</span>}
      <span className="context-mention-provider">{label}</span>
      <span className="session-mention-label">{title}</span>
      {tokens != null && tokens > 0 && <span className="session-mention-tok">{t("composer.sessionTokens", { count: tokens })}</span>}
      <button aria-label={t("composer.removeChip", { name: mention })} onClick={onRemove}>
        <XIcon size={12} stroke={2} />
      </button>
      <Popover anchor={chip} open={card.open && !!sessionId} onClose={card.close} placement="top" role="tooltip" className="context-mention-preview">
        {!preview && <span className="context-mention-meta">{t("composer.contextLoading")}</span>}
        {preview?.error && <span className="context-mention-error">{t("composer.contextError", { error: preview.error })}</span>}
        {preview?.data && (
          <>
            <b>{preview.data.title}</b>
            <span className="context-mention-meta">
              @{mention} · {t("composer.contextFetched", { date: fetchedDate(fmt, preview.data.fetched_at) })}
              {preview.data.truncated && ` · ${t("composer.contextTruncated")}`}
              {preview.data.redacted > 0 && ` · ${t("composer.contextRedacted", { count: preview.data.redacted })}`}
            </span>
            <pre>
              {preview.data.content.slice(0, PREVIEW_CHARS)}
              {preview.data.content.length > PREVIEW_CHARS ? "…" : ""}
            </pre>
          </>
        )}
      </Popover>
    </span>
  );
}
