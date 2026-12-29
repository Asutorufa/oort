import { useState } from "react";
import { errorText } from "../../api";
import { useT } from "../../i18n";
import { PNG_SCALE, type Picture } from "../../lib/share/capture";
import { copyPicture, saveBlob } from "../../lib/share/save";
import { copyText } from "../common";
import { useToast } from "../common/Toast";

/** Runs one action at a time, names it while it runs and says how it went. */
export function useShareActions() {
  const t = useT();
  const toast = useToast();
  const [busy, setBusy] = useState<string | null>(null);

  const run = async (name: string, action: () => Promise<void> | void) => {
    setBusy(name);
    try {
      await action();
    } catch (e) {
      toast(t("share.failed", { error: errorText(e) }), "error");
    } finally {
      setBusy(null);
    }
  };
  const noteSize = (p: Picture) => {
    // Twice the size of a very tall page fits no canvas.
    if (p.scale < PNG_SCALE - 0.1) toast(t("share.smaller"), "warn");
  };
  const copyPng = (draw: () => Promise<Picture>, name: string) =>
    run("copyPng", async () => {
      const { picture, copied, tooLarge } = await copyPicture(draw(), name);
      if (copied) toast(t("share.copiedPng"));
      else toast(t(tooLarge ? "share.copyPngLarge" : "share.copyPngFailed"), "warn");
      noteSize(picture);
    });
  const savePng = (draw: () => Promise<Picture>, name: string) =>
    run("png", async () => {
      const p = await draw();
      saveBlob(p.blob, name);
      noteSize(p);
    });
  const copyHtml = (getHtml: () => Promise<string>) =>
    run("copyHtml", async () => {
      await copyText(await getHtml());
      toast(t("share.copiedHtml"));
    });
  return { busy, run, copyPng, savePng, copyHtml };
}
