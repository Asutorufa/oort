/**
 * Import modal for Settings → Sticker packs: upload .zip / loose sticker files or fetch a
 * Telegram sticker set, kept out of the main layout so the pack list and sticker grid get full height.
 */
import { useRef, useState } from "react";
import { errorText } from "../../api";
import { stickers as api, type StickerPack } from "../../api/stickers";
import { Spinner, UploadIcon } from "../../brand/Icons";
import { ErrorBar, Modal } from "../common";
import { useToast } from "../common/Toast";
import { useResource } from "../../hooks/useResource";
import { useI18n } from "../../i18n";

export const STICKER_ACCEPT = ".zip,.png,.webp,.gif,.webm,.tgs,.toml";

export function StickerImportModal({
  onImported,
  onClose,
}: {
  onImported: (p: StickerPack) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const toast = useToast();
  const [busy, setBusy] = useState<"files" | "telegram" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [drag, setDrag] = useState(false);
  const [url, setUrl] = useState("");
  const [tokenOpen, setTokenOpen] = useState(false);
  const [token, setToken] = useState("");
  const settings = useResource(api.settings);
  const input = useRef<HTMLInputElement>(null);

  const importFiles = async (files: File[]) => {
    if (!files.length) return;
    setBusy("files");
    setError(null);
    try {
      const pack = await api.importFiles(files);
      toast(t("stickers.imported", { name: pack.name, count: pack.sticker_count }));
      onImported(pack);
      onClose();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(null);
    }
  };

  const fetchTelegram = async () => {
    if (!url.trim()) return;
    setBusy("telegram");
    setError(null);
    try {
      const pack = await api.importTelegram({
        url: url.trim(),
        token: token.trim() || undefined,
        save_token: !!token.trim(),
      });
      setUrl("");
      setToken("");
      setTokenOpen(false);
      void settings.reload();
      toast(t("stickers.imported", { name: pack.name, count: pack.sticker_count }));
      onImported(pack);
      onClose();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(null);
    }
  };

  const saveToken = async () => {
    try {
      await api.saveSettings({ telegram_bot_token: token.trim() || null });
      setToken("");
      setTokenOpen(false);
      void settings.reload();
      toast(t("stickers.tokenSaved"));
    } catch (e) {
      setError(errorText(e));
    }
  };

  const saved = settings.data?.telegram_bot_token;

  return (
    <Modal title={t("stickers.importModalTitle")} size="lg" onClose={onClose}>
      <div className="sticker-import-modal">
        <ErrorBar error={error} onDismiss={() => setError(null)} />
        <div className="sticker-import-grid">
          <div
            className={`sticker-drop${drag ? " drag" : ""}`}
            onDragOver={(e) => {
              e.preventDefault();
              setDrag(true);
            }}
            onDragLeave={() => setDrag(false)}
            onDrop={(e) => {
              e.preventDefault();
              setDrag(false);
              void importFiles([...e.dataTransfer.files]);
            }}
          >
            <UploadIcon size={22} />
            <strong>{t("stickers.dropTitle")}</strong>
            <span className="sticker-muted">{t("stickers.dropHint")}</span>
            <button type="button" className="btn small" disabled={busy !== null} onClick={() => input.current?.click()}>
              {busy === "files" ? <Spinner size={13} /> : null}
              {t("stickers.browse")}
            </button>
            <input
              ref={input}
              type="file"
              multiple
              accept={STICKER_ACCEPT}
              hidden
              onChange={(e) => {
                void importFiles([...(e.target.files ?? [])]);
                e.target.value = "";
              }}
            />
          </div>
          <div className="sticker-telegram">
            <div className="sticker-telegram-head">
              <strong>{t("stickers.telegramTitle")}</strong>
              <span className={`sticker-badge${saved ? " ok" : ""}`}>{saved ? t("stickers.tokenSet") : t("stickers.tokenMissing")}</span>
            </div>
            <div className="sticker-telegram-row">
              <input
                className="mono"
                value={url}
                placeholder="https://t.me/addstickers/…"
                spellCheck={false}
                autoCapitalize="off"
                onChange={(e) => setUrl(e.target.value)}
                onKeyDown={(e) => e.key === "Enter" && void fetchTelegram()}
              />
              <button type="button" className="btn small primary" disabled={busy !== null || !url.trim()} onClick={() => void fetchTelegram()}>
                {busy === "telegram" ? <Spinner size={13} /> : null}
                {t("stickers.fetch")}
              </button>
            </div>
            <span className="sticker-muted">
              {t("stickers.telegramHint")} ·{" "}
              <button type="button" className="text-btn" onClick={() => setTokenOpen((o) => !o)}>
                {t("stickers.setToken")}
              </button>
            </span>
            {tokenOpen && (
              <div className="sticker-telegram-row">
                <input
                  className="mono"
                  type="password"
                  value={token}
                  placeholder={saved ?? t("stickers.tokenPlaceholder")}
                  autoComplete="off"
                  onChange={(e) => setToken(e.target.value)}
                />
                <button type="button" className="btn small" onClick={() => void saveToken()}>
                  {token.trim() ? t("common.save") : t("stickers.forgetToken")}
                </button>
              </div>
            )}
          </div>
        </div>
      </div>
    </Modal>
  );
}
