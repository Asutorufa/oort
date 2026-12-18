import { useMemo, useState } from "react";
import { sessions as sessionsApi } from "../../api";
import type { SessionDetail } from "../../api/types";
import { useI18n } from "../../i18n";
import { updateDraft } from "../../lib/drafts";
import { useToast } from "../common/Toast";
import { fetchedDate, parseAttachedContexts, type AttachedContext } from "./attachedContext";

/**
 * Plugin context snapshots (#252) attached in the loaded part of the conversation, latest per
 * mention, with a re-fetch that attaches the current version to the next message.
 */
export function AttachedContextSection({ detail }: { detail: SessionDetail }) {
  const { t, fmt } = useI18n();
  const toast = useToast();
  const [busy, setBusy] = useState<string | null>(null);
  const contexts = useMemo(() => {
    const latest = new Map<string, AttachedContext & { seq: number }>();
    for (const m of detail.raw) {
      if (m.role !== "user") continue;
      const text = m.content.map((p) => (p.kind === "text" ? p.text : "")).join("");
      if (!text.includes("<attached_context")) continue;
      for (const c of parseAttachedContexts(text).contexts) latest.set(c.mention, { ...c, seq: m.seq });
    }
    return [...latest.values()].sort((a, b) => b.seq - a.seq);
  }, [detail.raw]);
  if (contexts.length === 0) return null;

  const refetch = async (mention: string) => {
    setBusy(mention);
    try {
      await sessionsApi.resolveContext(detail.id, mention, true);
      updateDraft(detail.id, (d) => ({ mentions: d.mentions.includes(mention) ? d.mentions : [...d.mentions, mention] }));
      toast(t("insp.contextRefetched", { mention }));
    } catch (e) {
      toast(t("insp.contextRefetchFailed", { error: e instanceof Error ? e.message : String(e) }), "error");
    } finally {
      setBusy(null);
    }
  };

  return (
    <section>
      <h4 title={t("insp.attachedContextHint")}>{t("insp.attachedContext")}</h4>
      <ul className="insp-context-list">
        {contexts.map((c) => (
          <li key={c.mention}>
            <div className="insp-context-main">
              <b title={c.uri ?? c.title}>{c.title}</b>
              <small>
                @{c.mention} · {fetchedDate(fmt, c.fetchedAt)}
                {c.truncated && ` · ${t("composer.contextTruncated")}`}
              </small>
            </div>
            <button className="insp-action" disabled={busy !== null} onClick={() => void refetch(c.mention)}>
              {t("insp.contextRefetch")}
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}
