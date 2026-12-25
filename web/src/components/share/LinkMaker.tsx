import { useState } from "react";
import { shareLinks, type SharedLink, type ShareSource } from "../../api/share";
import { CopyIcon, ExternalLinkIcon, Spinner } from "../../brand/Icons";
import { LinkIcon } from "../../brand/AppIcons";
import { useT, type Key } from "../../i18n";
import { copyText } from "../common";
import { useToast } from "../common/Toast";
import { Select } from "../ui";
import { useShareActions } from "./useShareActions";

export type Expiry = "never" | "day" | "week" | "month";
const DAY = 86_400_000;
const LENGTH: Record<Expiry, number | null> = { day: DAY, week: 7 * DAY, month: 30 * DAY, never: null };

export const expiryTime = (e: Expiry) => (LENGTH[e] === null ? null : Date.now() + LENGTH[e]);

export function ExpirySelect({ value, onChange, label }: { value: Expiry | null; onChange: (e: Expiry) => void; label?: string }) {
  const t = useT();
  return (
    <Select<Expiry>
      ariaLabel={label ?? t("share.link.expiry")}
      placeholder={label}
      value={value}
      onChange={onChange}
      options={(Object.keys(LENGTH) as Expiry[]).map((e) => ({ value: e, label: t(`share.link.${e}` as Key) }))}
    />
  );
}

/** Creates a read-only link to what `source` is right now, and shows it. */
export function LinkMaker({ source, disabled }: { source: () => ShareSource | null; disabled?: boolean }) {
  const t = useT();
  const toast = useToast();
  const { busy, run } = useShareActions();
  const [expiry, setExpiry] = useState<Expiry>("week");
  const [link, setLink] = useState<SharedLink | null>(null);

  const create = () =>
    run("link", async () => {
      const s = source();
      if (!s) return;
      const made = await shareLinks.create(s, expiryTime(expiry));
      setLink(made);
      await copyText(shareLinks.url(made));
      toast(t("share.link.created"));
    });

  return (
    <div className="share-link">
      <div className="share-link-row">
        <span className="export-label">{t("share.link.expiry")}</span>
        <ExpirySelect value={expiry} onChange={setExpiry} />
        <button type="button" className="btn" disabled={disabled || busy !== null} onClick={() => void create()}>
          {busy ? <Spinner size={12} /> : <LinkIcon size={13} />}
          {t("share.link")}
        </button>
      </div>
      {link && (
        <div className="share-link-row">
          <input readOnly className="mono share-link-url" value={shareLinks.url(link)} aria-label={t("share.link")} onFocus={(e) => e.currentTarget.select()} />
          <button
            type="button"
            className="btn"
            onClick={async () => {
              await copyText(shareLinks.url(link));
              toast(t("share.link.created"));
            }}
          >
            <CopyIcon size={13} />
            {t("share.link.copy")}
          </button>
          <a className="btn" href={shareLinks.url(link)} target="_blank" rel="noreferrer">
            <ExternalLinkIcon size={13} />
            {t("share.link.open")}
          </a>
        </div>
      )}
      <p className="share-note">{t("share.link.hint")}</p>
    </div>
  );
}
