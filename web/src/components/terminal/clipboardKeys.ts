/** What a key press in the terminal means for the clipboard (#227). */
export type ClipboardKeyAction =
  /** Copy the selection; the key does not reach the shell. */
  | "copy"
  /** Ctrl+Shift+C with nothing selected: nothing to copy, and no `^C` either. */
  | "swallow"
  /** Ctrl+V: let the browser's own `paste` event bring the text in (no `^V`). */
  | "paste-native"
  /** Ctrl+Shift+V: read the clipboard and paste it. */
  | "paste-read";

export interface KeyLike {
  type: string;
  key: string;
  code?: string;
  ctrlKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
  metaKey: boolean;
}

const letter = (ev: KeyLike): string => {
  if (ev.code?.startsWith("Key")) return ev.code.slice(3).toLowerCase();
  return ev.key.toLowerCase();
};

/**
 * The clipboard meaning of `ev`, or `null` when xterm should handle the key as usual. On macOS
 * Cmd+C / Cmd+V already work natively and Ctrl+C / Ctrl+V stay control characters.
 */
export function clipboardKeyAction(ev: KeyLike, isMac: boolean, hasSelection: boolean): ClipboardKeyAction | null {
  if (ev.type !== "keydown" || isMac) return null;
  if (!ev.ctrlKey || ev.altKey || ev.metaKey) return null;
  switch (letter(ev)) {
    case "c":
      if (hasSelection) return "copy";
      return ev.shiftKey ? "swallow" : null;
    case "v":
      return ev.shiftKey ? "paste-read" : "paste-native";
    default:
      return null;
  }
}

/** Whether the browser runs on macOS (or iOS), where Cmd is the clipboard modifier. */
export function isMacPlatform(): boolean {
  if (typeof navigator === "undefined") return false;
  const nav = navigator as Navigator & { userAgentData?: { platform?: string } };
  const platform = nav.userAgentData?.platform || nav.platform || nav.userAgent || "";
  return /mac|iphone|ipad|ipod/i.test(platform);
}
