/** Settings → General: read-only links to shared snapshots (#305). */
import { useState } from "react";
import { errorText } from "../../api";
import { shareLinks, type SharedLink } from "../../api/share";
import { CopyIcon, ExternalLinkIcon } from "../../brand/Icons";
import { copyText, ErrorBar } from "../../components/common";
import { useToast } from "../../components/common/Toast";
import { ExpirySelect, expiryTime } from "../../components/share/LinkMaker";
import { useResource } from "../../hooks/useResource";
import { useI18n, type Key } from "../../i18n";

const size = (n: number) => (n < 1024 * 1024 ? `${Math.max(1, Math.round(n / 1024))} KB` : `${(n / 1024 / 1024).toFixed(1)} MB`);

const stateOf = (l: SharedLink, now: number) => (l.revoked_at ? "revoked" : l.expires_at && l.expires_at <= now ? "expired" : "active");

export function SharedLinks() {
  const { t, fmt } = useI18n();
  const toast = useToast();
  const links = useResource(shareLinks.list);
  const [error, setError] = useState<string | null>(null);
  const act = async (action: () => Promise<unknown>) => {
    setError(null);
    try {
      await action();
    } catch (e) {
      setError(errorText(e));
    }
    await links.reload();
  };
  const now = Date.now();

  return (
    <section className="backup" aria-labelledby="shared-links-heading">
      <div className="voice-section-head" id="shared-links-heading">
        {t("share.links.title")}
      </div>
      <p className="backup-desc">{t("share.links.desc")}</p>
      <ErrorBar error={error ?? links.error} />
      {links.data?.length === 0 && <p className="backup-empty">{t("share.links.empty")}</p>}
      {!!links.data?.length && (
        <ul className="share-links">
          {links.data.map((l) => {
            const state = stateOf(l, now);
            return (
              <li key={l.id} className="share-links-item">
                <div className="share-links-text">
                  <div className="share-links-title">
                    <span>{l.title || t("common.untitled")}</span>
                    <span className={`pill ${state === "active" ? "ok" : ""}`}>{t(`share.links.${state}`)}</span>
                  </div>
                  <div className="backup-file-meta">
                    {[
                      t(`share.kind.${l.kind}` as Key),
                      size(l.size_bytes),
                      t("share.links.created", { date: fmt.date(l.created_at) }),
                      l.expires_at ? t("share.links.expires", { date: fmt.date(l.expires_at) }) : t("share.links.noExpiry"),
                    ].join(" · ")}
                  </div>
                </div>
                <div className="share-links-actions">
                  {state === "active" && (
                    <>
                      <button
                        type="button"
                        className="btn ghost icon"
                        title={t("share.link.copy")}
                        aria-label={t("share.link.copy")}
                        onClick={async () => {
                          await copyText(shareLinks.url(l));
                          toast(t("share.link.created"));
                        }}
                      >
                        <CopyIcon size={14} />
                      </button>
                      <a className="btn ghost icon" href={shareLinks.url(l)} target="_blank" rel="noreferrer" title={t("share.link.open")} aria-label={t("share.link.open")}>
                        <ExternalLinkIcon size={14} />
                      </a>
                    </>
                  )}
                  {state !== "revoked" && (
                    <>
                      <ExpirySelect value={null} label={t("share.links.setExpiry")} onChange={(e) => void act(() => shareLinks.setExpiry(l.id, expiryTime(e)))} />
                      <button type="button" className="btn small" onClick={() => void act(() => shareLinks.revoke(l.id))}>
                        {t("share.links.revoke")}
                      </button>
                    </>
                  )}
                  <button type="button" className="btn small danger-outline" onClick={() => void act(() => shareLinks.remove(l.id))}>
                    {t("share.links.delete")}
                  </button>
                </div>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
