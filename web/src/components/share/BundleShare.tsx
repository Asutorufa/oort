import { useEffect, useRef, useState } from "react";
import { errorText } from "../../api";
import { share, type AgentPayload, type PromptPayload, type ShareBundle, type ShareKind } from "../../api/share";
import { CopyIcon, DownloadIcon, ImageIcon, Spinner } from "../../brand/Icons";
import { useT, type Key } from "../../i18n";
import { blobToDataUrl, captureElement } from "../../lib/share/capture";
import { saveBlob, saveText } from "../../lib/share/save";
import { fileStem } from "../../lib/share/sources";
import { currentLook, useTheme } from "../../theme/ThemeProvider";
import { copyText, ErrorBar, Modal } from "../common";
import { useToast } from "../common/Toast";
import { LinkMaker } from "./LinkMaker";
import { ShareCard } from "./ShareCard";
import { useShareActions } from "./useShareActions";

export const FILE_EXTENSION = ".oort-share.json";

const commas = (s: string) => [...new Set(s.split(",").map((x) => x.trim()).filter(Boolean))];

/** A bot, preset or prompt template as a file, a picture with the file inside, or a page. */
export function BundleShare({ kind, id, name, onClose }: { kind: ShareKind; id: string; name: string; onClose: () => void }) {
  const t = useT();
  const { mode } = useTheme();
  const toast = useToast();
  const [exported, setExported] = useState<ShareBundle | null>(null);
  const [form, setForm] = useState({ name: "", description: "", author: "", tags: "" });
  const [error, setError] = useState<string | null>(null);
  const card = useRef<HTMLDivElement>(null);
  const { busy, run } = useShareActions();

  useEffect(() => {
    let gone = false;
    share
      .bundle(kind, id)
      .then((b) => {
        if (gone) return;
        setExported(b);
        setForm({ name: b.meta.name, description: b.meta.description, author: b.meta.author ?? "", tags: b.meta.tags.join(", ") });
      })
      .catch((e) => !gone && setError(errorText(e)));
    return () => {
      gone = true;
    };
  }, [kind, id]);

  const set = (k: keyof typeof form, v: string) => setForm((f) => ({ ...f, [k]: v }));
  const bundle: ShareBundle | null = exported && {
    ...exported,
    meta: { ...exported.meta, name: form.name.trim() || exported.meta.name, description: form.description.trim(), author: form.author.trim() || undefined, tags: commas(form.tags) },
  };
  const prompt = exported && (kind === "prompt_template" ? (exported.payload as PromptPayload).prompt : (exported.payload as AgentPayload).system_prompt);
  const stem = fileStem(form.name || name, kind);
  const json = () => `${JSON.stringify(bundle, null, 2)}\n`;

  const saveCard = () =>
    run("card", async () => {
      if (!card.current || !bundle) return;
      const { blob } = await captureElement(card.current);
      const png = (await blobToDataUrl(blob)).split(",", 2)[1];
      saveBlob(await share.card(png, bundle), `${stem}.oort-share.png`);
    });

  return (
    <Modal title={t("share.bundle.title", { name })} subtitle={t("share.bundle.subtitle")} size="lg" onClose={onClose}>
      <ErrorBar error={error} />
      {!bundle && !error && <Spinner size={16} />}
      {bundle && (
        <>
          <div className="share-grid even">
            <div className="share-side">
              <label className="share-field">
                <span className="export-label">{t("share.bundle.name")}</span>
                <input value={form.name} onChange={(e) => set("name", e.target.value)} />
              </label>
              <label className="share-field">
                <span className="export-label">{t("share.bundle.description")}</span>
                <textarea rows={2} value={form.description} onChange={(e) => set("description", e.target.value)} />
              </label>
              <div className="export-grid">
                <label className="share-field">
                  <span className="export-label">{t("share.bundle.author")}</span>
                  <input value={form.author} onChange={(e) => set("author", e.target.value)} />
                </label>
                <label className="share-field">
                  <span className="export-label">{t("share.bundle.tags")}</span>
                  <input value={form.tags} placeholder={t("share.bundle.tagsHint")} onChange={(e) => set("tags", e.target.value)} />
                </label>
              </div>
            </div>
            <div className="share-card-frame">
              <ShareCard ref={card} bundle={bundle} />
            </div>
          </div>
          <div className="share-field">
            <span className="export-label">{t("share.bundle.prompt")}</span>
            <pre className="share-prompt">{prompt}</pre>
            <p className="share-note">
              {t("share.bundle.promptWarn")} {t("share.bundle.clean")}
            </p>
          </div>
          <div className="share-actions">
            <button type="button" className="btn primary" disabled={busy !== null} onClick={() => saveText(json(), `${stem}${FILE_EXTENSION}`, "application/json")}>
              <DownloadIcon size={13} />
              {t("share.bundle.download")}
            </button>
            <button
              type="button"
              className="btn"
              onClick={async () => {
                await copyText(json());
                toast(t("share.bundle.copied"));
              }}
            >
              <CopyIcon size={13} />
              {t("share.bundle.copy")}
            </button>
            <button type="button" className="btn" disabled={busy !== null} title={t("share.bundle.cardHint")} onClick={() => void saveCard()}>
              {busy === "card" ? <Spinner size={12} /> : <ImageIcon size={13} />}
              {t("share.bundle.card")}
            </button>
          </div>
          <p className="share-note">{t("share.bundle.cardHint")}</p>
          <LinkMaker source={() => ({ type: "bundle", bundle, look: currentLook(mode) })} />
        </>
      )}
    </Modal>
  );
}

export const kindKey = (kind: ShareKind) => `share.kind.${kind}` as Key;
