import type { ShareKind, ShareSource } from "../../api/share";

/** What a share dialog is opened for. */
export type ShareTarget =
  | { type: "conversation"; sessionId: string; title: string; /** The theme of the chat (#309), if it has its own. */ accent?: string }
  | { type: "bundle"; kind: ShareKind; id: string; name: string }
  | { type: "link"; title: string; source: ShareSource }
  | { type: "import"; file?: Blob };

const OPEN = "oort:share";
const IMPORTED = "oort:share-imported";

/** Opens the dialog; `ShareHost` is mounted once in the app. */
export const openShare = (target: ShareTarget) => window.dispatchEvent(new CustomEvent(OPEN, { detail: target }));

export function onOpenShare(fn: (target: ShareTarget) => void): () => void {
  const on = (e: Event) => fn((e as CustomEvent<ShareTarget>).detail);
  window.addEventListener(OPEN, on);
  return () => window.removeEventListener(OPEN, on);
}

/** Tells the lists that a share file has been imported; done when they have loaded it. */
export async function announceImport(): Promise<void> {
  const loading: Promise<unknown>[] = [];
  window.dispatchEvent(new CustomEvent(IMPORTED, { detail: loading }));
  await Promise.allSettled(loading);
}

export function onImported(reload: () => Promise<unknown>): () => void {
  const on = (e: Event) => (e as CustomEvent<Promise<unknown>[]>).detail.push(reload());
  window.addEventListener(IMPORTED, on);
  return () => window.removeEventListener(IMPORTED, on);
}
