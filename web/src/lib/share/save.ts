/** Getting a picture, a page or a file out of the browser. */
import type { Picture } from "./capture";
import { fitsClipboard } from "./scale";

export function saveBlob(blob: Blob, name: string) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  document.body.appendChild(a);
  a.click();
  a.remove();
  // Some browsers read the file only after the click has returned.
  window.setTimeout(() => URL.revokeObjectURL(url), 10_000);
}

export const saveText = (text: string, name: string, type: string) => saveBlob(new Blob([text], { type: `${type};charset=utf-8` }), name);

/**
 * Copies a picture that is still being drawn: the clipboard is asked for at once, while the click
 * still counts. Without a clipboard for pictures (plain HTTP, some browsers), or with a picture too
 * large for it, it is downloaded.
 */
export async function copyPicture(picture: Promise<Picture>, name: string): Promise<{ picture: Picture; copied: boolean; tooLarge: boolean }> {
  let copied = false;
  try {
    const item = new ClipboardItem({ "image/png": picture.then((p) => (fitsClipboard(p) ? p.blob : Promise.reject(new Error("too large")))) });
    await navigator.clipboard.write([item]);
    copied = true;
  } catch {
    // There is no clipboard, it is too large, or it failed, which `await picture` reports.
  }
  const done = await picture;
  if (!copied) saveBlob(done.blob, name);
  return { picture: done, copied, tooLarge: !fitsClipboard(done) };
}
